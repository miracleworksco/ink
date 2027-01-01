use super::*;

#[test]
fn a_film_that_counts_part_of_a_ledge_twice_is_unresolved() {
    let grid = crate::octree::Grid::new([0.0; 3], 1.0);
    let patch = crate::surface::Patch { lines: [0.0, 0.0, 3.0], rim: [0.0, 0.0, 0.05], ..Default::default() };
    let film = |area| {
        let mut covered = Coverage::default();
        covered.add(&grid, [0.5; 3], [0.0, 0.0, 1.0], area, |p| p);
        SurfaceMeasure::of("air", "convection", None, &covered, vec![([0; 3], patch)])
    };
    assert!(film(3.02).unseen().is_none());
    let over = film(3.75);
    assert!((over.excess - 0.7).abs() < 1e-12 && over.shortfall == 0.0, "{over:?}");
    assert!(over.unseen().unwrap().contains("counted 0.7000 mm2 more than the line survey allows"));
}

#[test]
fn report_name_replaces_every_load_and_fix_name() {
    let unseen_load = SurfaceMeasure {
        name: "old_press".into(),
        kind: "load".into(),
        subject: Some(Subject::Load(1)),
        covered: 2.0,
        lines: 5.0,
        uncertainty: 0.1,
        shortfall: 2.9,
        excess: 0.0,
        unused_pressure: false,
        spread: [0.0; 3],
    };
    let unseen_fix = SurfaceMeasure {
        name: "old_seat".into(),
        kind: "fix".into(),
        subject: Some(Subject::Fix(0)),
        covered: 1.0,
        lines: 4.0,
        uncertainty: 0.1,
        shortfall: 2.9,
        excess: 0.0,
        unused_pressure: false,
        spread: [0.0; 3],
    };
    let mut buckle = Buckle::failed(format!("the reflected part's prestress is unresolved: {}", unseen_load.unseen().unwrap()));
    buckle.unseen = Some(Box::new(unseen_load.clone()));
    let mut report = Report {
        applied: vec![("body".into(), [0.0; 3]), ("old_push".into(), [1.0, 0.0, 0.0]), ("old_press".into(), [0.0, 1.0, 0.0])],
        reactions: vec![("old_seat".into(), [0.0; 3]), ("old_wall".into(), [0.0; 3]), ("old_pin".into(), [0.0; 3])],
        free_motions: vec![("old_pin".into(), vec![("slide along (1, 0, 0) (mm)".into(), 0.2)])],
        free_motion_fixes: vec![2],
        load_spread: vec![("old_push".into(), [0.1; 3]), ("old_press".into(), [1.0; 3])],
        surface_measures: vec![unseen_fix, unseen_load],
        incomplete: vec![
            Incomplete::Pressure { applied: 2, at: [1.0, 2.0, 3.0], lost: 0.5, variation: 0.1, meant: 1.0 },
            Incomplete::DuplicateCut { fix: 1 },
            Incomplete::SharedHold { fixes: [0, 2], at: [0.0; 3] },
            Incomplete::Held(HeldIssue::AbsorbedActed { fix: 1, at: [0.0; 3], by: Actor::Load { index: 0, heat: false }, refine: 0.25 }),
            Incomplete::Held(HeldIssue::DroppedActed { fix: 1, at: [0.0; 3], by: Actor::Load { index: 0, heat: true } }),
            Incomplete::Held(HeldIssue::SliverActed { fix: 1, at: [0.0; 3], by: Actor::Film(0) }),
            Incomplete::Held(HeldIssue::LipActed {
                fix: 1,
                thin: 0.01,
                at: [0.0; 3],
                area: 1.0,
                limit: 0.1,
                two_cells: 1.0,
                within: true,
                by: Actor::Load { index: 1, heat: false },
            }),
            Incomplete::Held(HeldIssue::AbsorbedSlivers { fix: 2, volume: 0.001, cells: 3, at: [0.0; 3] }),
        ],
        buckle: Some(buckle),
        warnings_raw: vec![
            Warning::ContactCorner { fix: 0, area: 1.5, owners: vec![1, 2] },
            Warning::IdleLip { fix: 1, thin: 0.01, at: [0.0; 3], area: 1.0, limit: 0.1, two_cells: 1.0, held_by: Some(2) },
            Warning::IdleLip { fix: 1, thin: 0.01, at: [0.0; 3], area: 1.0, limit: 0.1, two_cells: 1.0, held_by: None },
            Warning::Held(HeldIssue::AbsorbedSlivers { fix: 2, volume: 0.001, cells: 3, at: [0.0; 3] }),
            Warning::LoadInsideFix { load: 0, heat: false, share: 0.8 },
            Warning::LoadNearSupport { load: 1, share: 0.9, margin: 2.0 },
            Warning::UnseenMeasure { measure: 0 },
            Warning::UnseenMeasure { measure: 1 },
            Warning::PressureLost { load: 1, lost: 2.0, all: 5.0, solved: true },
            Warning::BucklingUnresolved,
        ],
        ..Report::default()
    };
    report.render_warnings(&["old_push", "old_press"], &["old_seat", "old_wall", "old_pin"]);
    let mut back: Report = serde_json::from_slice(&serde_json::to_vec(&report).unwrap()).unwrap();
    back.name(&["new_shove", "new_flank"], &["new_cradle", "new_zeta", "new_alpha"]);

    assert_eq!(back.applied.iter().map(|e| e.0.as_str()).collect::<Vec<_>>(), ["body", "new_shove", "new_flank"]);
    assert_eq!(back.reactions.iter().map(|e| e.0.as_str()).collect::<Vec<_>>(), ["new_cradle", "new_zeta", "new_alpha"]);
    assert_eq!(back.free_motions[0].0, "new_alpha");
    assert_eq!(back.load_spread.iter().map(|e| e.0.as_str()).collect::<Vec<_>>(), ["new_shove", "new_flank"]);
    assert_eq!(back.surface_measures.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["new_cradle", "new_flank"]);

    let reasons: Vec<String> = back.incomplete.iter().map(|e| e.reason(&back)).collect();
    let all_text = format!("{}\n{}\n{}", back.warnings.join("\n"), reasons.join("\n"), back.buckle.as_ref().unwrap().failure.as_deref().unwrap_or(""));
    for old in ["old_push", "old_press", "old_seat", "old_wall", "old_pin"] {
        assert!(!all_text.contains(old), "stale {old:?} in:\n{all_text}");
    }
    assert!(back.warnings[0].contains("contact 'new_cradle' leaves") && back.warnings[0].contains("('new_alpha', 'new_zeta')"), "{}", back.warnings[0]);
    assert!(back.warnings[1].contains("fix 'new_zeta'") && back.warnings[1].contains("which fix 'new_alpha' holds"), "{}", back.warnings[1]);
    assert!(back.warnings[6].contains("fix 'new_cradle' acts on"), "{}", back.warnings[6]);
    assert!(back.warnings[7].contains("load 'new_flank' acts on"), "{}", back.warnings[7]);
    assert!(back.warnings[8].contains("load 'new_flank' (a pressure)"), "{}", back.warnings[8]);
    assert!(back.warnings[9].contains("buckling not resolved:") && back.warnings[9].contains("load 'new_flank'"), "{}", back.warnings[9]);
    assert!(back.buckle.as_ref().unwrap().failure.as_deref().unwrap().contains("load 'new_flank'"));
    assert!(reasons[3].contains("fix 'new_zeta'") && reasons[3].contains("load 'new_shove'"), "{}", reasons[3]);
    assert!(reasons[4].contains("fix 'new_zeta'") && reasons[4].contains("source 'new_shove'"), "{}", reasons[4]);
    assert!(reasons[5].contains("fix 'new_zeta'") && reasons[5].contains("film 'new_cradle'"), "{}", reasons[5]);
    assert!(reasons[6].contains("fix 'new_zeta'") && reasons[6].contains("load 'new_flank'"), "{}", reasons[6]);
    assert!(reasons[7].contains("fix 'new_alpha'"), "{}", reasons[7]);
    assert!(back.valid_ordinals(2, 3, true));

    back.name(&["new_flank", "new_shove"], &["new_alpha", "new_cradle", "new_zeta"]);
    assert_eq!(back.applied.iter().map(|e| e.0.as_str()).collect::<Vec<_>>(), ["body", "new_flank", "new_shove"]);
    assert_eq!(back.reactions.iter().map(|e| e.0.as_str()).collect::<Vec<_>>(), ["new_alpha", "new_cradle", "new_zeta"]);
    assert_eq!(back.free_motions[0].0, "new_zeta");
    assert_eq!(back.load_spread.iter().map(|e| e.0.as_str()).collect::<Vec<_>>(), ["new_flank", "new_shove"]);
    assert_eq!(back.surface_measures.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["new_alpha", "new_shove"]);
    let swapped_reasons: Vec<String> = back.incomplete.iter().map(|e| e.reason(&back)).collect();
    assert!(swapped_reasons[0].contains("pressure load 'new_shove'"), "{}", swapped_reasons[0]);
    assert!(swapped_reasons[1].contains("fix 'new_cradle'"), "{}", swapped_reasons[1]);
    assert!(swapped_reasons[2].contains("fixes 'new_alpha' and 'new_zeta'"), "{}", swapped_reasons[2]);
    assert!(swapped_reasons[3].contains("fix 'new_cradle'") && swapped_reasons[3].contains("load 'new_flank'"), "{}", swapped_reasons[3]);
    assert!(swapped_reasons[5].contains("fix 'new_cradle'") && swapped_reasons[5].contains("film 'new_alpha'"), "{}", swapped_reasons[5]);
    assert!(swapped_reasons[6].contains("fix 'new_cradle'") && swapped_reasons[6].contains("load 'new_shove'"), "{}", swapped_reasons[6]);
    assert!(back.warnings[0].contains("contact 'new_alpha' leaves") && back.warnings[0].contains("('new_cradle', 'new_zeta')"), "{}", back.warnings[0]);
    assert!(back.warnings[9].contains("buckling not resolved:") && back.warnings[9].contains("load 'new_shove'"), "{}", back.warnings[9]);

    back.warnings_raw.push(Warning::Plain("buckles at 0.50 of the loads".into()));
    back.render_warnings(&["new_flank", "new_shove"], &["new_alpha", "new_cradle", "new_zeta"]);
    assert!(back.warnings.iter().any(|w| w.starts_with("buckles")));
    assert!(back.warnings.iter().any(|w| w.starts_with("buckling not resolved")));
    back.drop_buckling_warnings();
    assert_eq!(back.warnings.len(), back.warnings_raw.len());
    back.name(&["load_a", "load_b"], &["fix_a", "fix_b", "fix_c"]);
    assert!(back.warnings.iter().all(|w| !w.starts_with("buckles") && !w.starts_with("buckling not resolved")), "{:?}", back.warnings);
}

#[test]
fn out_of_range_ordinals_fail_validation_and_never_panic() {
    let valid_measure = |subject| SurfaceMeasure { name: "m".into(), kind: "load".into(), subject, ..Default::default() };
    let base = || {
        let mut r = Report {
            applied: vec![("body".into(), [0.0; 3]), ("l0".into(), [1.0, 0.0, 0.0])],
            reactions: vec![("f0".into(), [0.0; 3])],
            load_spread: vec![("l0".into(), [0.1; 3])],
            free_motions: vec![("f0".into(), vec![])],
            free_motion_fixes: vec![0],
            surface_measures: vec![valid_measure(Some(Subject::Load(0)))],
            warnings_raw: vec![Warning::LoadNearSupport { load: 0, share: 1.0, margin: 1.0 }],
            ..Report::default()
        };
        r.render_warnings(&["l0"], &["f0"]);
        r
    };
    assert!(base().valid_ordinals(1, 1, true));

    let bad_cases: Vec<(&str, Report)> = vec![
        ("surface_measure load", {
            let mut r = base();
            r.surface_measures[0].subject = Some(Subject::Load(1));
            r
        }),
        ("surface_measure fix", {
            let mut r = base();
            r.surface_measures[0].subject = Some(Subject::Fix(1));
            r
        }),
        ("surface_measure none", {
            let mut r = base();
            r.surface_measures[0].subject = None;
            r
        }),
        ("held_issue fix", {
            let mut r = base();
            r.incomplete.push(Incomplete::Held(HeldIssue::AbsorbedSlivers { fix: 1, volume: 0.1, cells: 1, at: [0.0; 3] }));
            r
        }),
        ("held_issue load actor", {
            let mut r = base();
            r.incomplete.push(Incomplete::Held(HeldIssue::DroppedActed { fix: 0, at: [0.0; 3], by: Actor::Load { index: 1, heat: false } }));
            r
        }),
        ("held_issue film actor", {
            let mut r = base();
            r.incomplete.push(Incomplete::Held(HeldIssue::SliverActed { fix: 0, at: [0.0; 3], by: Actor::Film(1) }));
            r
        }),
        ("incomplete pressure", {
            let mut r = base();
            r.incomplete.push(Incomplete::Pressure { applied: 2, at: [0.0; 3], lost: 1.0, variation: 0.0, meant: 1.0 });
            r
        }),
        ("incomplete duplicate cut", {
            let mut r = base();
            r.incomplete.push(Incomplete::DuplicateCut { fix: 1 });
            r
        }),
        ("incomplete shared hold", {
            let mut r = base();
            r.incomplete.push(Incomplete::SharedHold { fixes: [0, 1], at: [0.0; 3] });
            r
        }),
        ("warning load", {
            let mut r = base();
            r.warnings_raw = vec![Warning::PressureLost { load: 1, lost: 1.0, all: 2.0, solved: true }];
            r
        }),
        ("warning contact owner", {
            let mut r = base();
            r.warnings_raw = vec![Warning::ContactCorner { fix: 0, area: 1.0, owners: vec![1] }];
            r
        }),
        ("warning idle lip held_by", {
            let mut r = base();
            r.warnings_raw = vec![Warning::IdleLip { fix: 0, thin: 0.01, at: [0.0; 3], area: 1.0, limit: 0.1, two_cells: 1.0, held_by: Some(1) }];
            r
        }),
        ("warning unseen measure", {
            let mut r = base();
            r.warnings_raw = vec![Warning::UnseenMeasure { measure: 1 }];
            r
        }),
        ("free_motion_fixes oob", {
            let mut r = base();
            r.free_motion_fixes = vec![1];
            r
        }),
        ("free_motion_fixes len", {
            let mut r = base();
            r.free_motion_fixes.clear();
            r
        }),
        ("buckle unseen oob", {
            let mut r = base();
            let mut b = Buckle::failed("unresolved".into());
            b.unseen = Some(Box::new(valid_measure(Some(Subject::Load(1)))));
            r.buckle = Some(b);
            r
        }),
        ("possible_cuts oob", {
            let mut r = base();
            r.possible_cuts.push((1, 0, 0.0));
            r
        }),
        ("possible_cuts invalid axis", {
            let mut r = base();
            r.possible_cuts.push((0, 3, 0.0));
            r
        }),
        ("unstated_holds oob", {
            let mut r = base();
            r.unstated_holds.push(1);
            r
        }),
        ("warnings length mismatch", {
            let mut r = base();
            r.warnings_raw.clear();
            r
        }),
    ];
    for (label, r) in bad_cases {
        assert!(!r.valid_ordinals(1, 1, true), "expected invalid for {label}");
    }

    let empty = Report::default();
    for inc in [
        Incomplete::Pressure { applied: 5, at: [0.0; 3], lost: 1.0, variation: 0.0, meant: 1.0 },
        Incomplete::DuplicateCut { fix: 5 },
        Incomplete::SharedHold { fixes: [3, 4], at: [0.0; 3] },
        Incomplete::Held(HeldIssue::DroppedActed { fix: 2, at: [0.0; 3], by: Actor::Load { index: 7, heat: false } }),
        Incomplete::Held(HeldIssue::SliverActed { fix: 2, at: [0.0; 3], by: Actor::Film(7) }),
    ] {
        assert!(!inc.reason(&empty).is_empty());
    }
}
