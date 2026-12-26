use ink_viewport::frame::{Switches, first_hit, lit_passes_hi};

static MOST: std::sync::Mutex<(u32, u32)> = std::sync::Mutex::new((0, 0));

fn translates(name: &str, text: &str) {
    let module = naga::front::wgsl::parse_str(text).unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(text)));
    let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(&module).unwrap_or_else(|e| panic!("{name}: {e:?}"));
    for (k, entry) in module.entry_points.iter().enumerate() {
        let ep = info.get_entry_point(k);
        let used: Vec<&naga::GlobalVariable> = module.global_variables.iter().filter(|(h, _)| !ep[*h].is_empty()).map(|(_, g)| g).collect();
        let storage = used.iter().filter(|g| matches!(g.space, naga::AddressSpace::Storage { .. })).count() as u32;
        let group = used.iter().filter(|g| matches!(g.space, naga::AddressSpace::WorkGroup)).map(|g| module.types[g.ty].inner.size(module.to_ctx())).sum::<u32>();
        if entry.name == "ao" {
            let mut bindings: Vec<_> = used.iter().filter_map(|g| g.binding.map(|b| (b.group, b.binding))).collect();
            bindings.sort_unstable();
            let has_geo_hi = text.lines().any(|l| l.contains("var geo_hi:") && !l.trim_start().starts_with("//"));
            let expected: &[u32] = if has_geo_hi { &[0, 1, 2, 4, 5, 7, 20, 21, 40, 41] } else { &[0, 1, 2, 4, 7, 20, 21, 40, 41] };
            assert_eq!(bindings, expected.iter().map(|&b| (0, b)).collect::<Vec<_>>(), "AO must reuse the lamp's buffers");
        }
        if entry.name.starts_with("fbin_") {
            let mut bindings: Vec<_> = used.iter().filter_map(|g| g.binding.map(|b| b.binding)).collect();
            bindings.sort_unstable();
            let has_geo_hi = text.lines().any(|l| l.contains("var geo_hi:") && !l.trim_start().starts_with("//"));
            let expected: &[u32] = if has_geo_hi { &[4, 5, 7, 49, 50, 52] } else { &[4, 7, 49, 50, 52] };
            assert_eq!(bindings, expected, "{name}: {}: the bindings lit/mod.rs `formula_bins` gives", entry.name);
        }
        let mut m = MOST.lock().unwrap();
        *m = (m.0.max(storage), m.1.max(group));
    }
    naga::back::spv::write_vec(&module, &info, &Default::default(), None).unwrap_or_else(|e| panic!("{name}, SPIR-V: {e}"));
    naga::back::msl::write_string(&module, &info, &Default::default(), &Default::default()).unwrap_or_else(|e| panic!("{name}, MSL: {e}"));
    let mut hlsl = String::new();
    let (options, pipeline) = (naga::back::hlsl::Options::default(), naga::back::hlsl::PipelineOptions::default());
    naga::back::hlsl::Writer::new(&mut hlsl, &options, &pipeline).write(&module, &info, None).unwrap_or_else(|e| panic!("{name}, HLSL: {e}"));
}

#[test]
fn every_pass_of_every_program_translates() {
    let eye = ink_viewport::frame::eye_text();
    for (stats, fused) in [(false, false), (true, true)] {
        let text = first_hit(&Switches { stats, fused, entry: true, ..Default::default() });
        assert!(!text.lines().any(|l| l.starts_with("//E:") || (stats && l.starts_with("//S:"))), "a switched line was left as a comment");
        translates(&format!("first hit, stats {stats}, fused {fused}"), &text);
    }
    use ink_viewport::shapes::{Moving, MovingPart};
    let grids = std::sync::Arc::new(vec![ink_viewport::grids::Grid::new([0.0; 3], 0.5, [2, 2, 2], vec![0.0; 8])]);
    let part = |body: u32, first: u32| MovingPart {
        body,
        bodies: vec![body],
        formula: every_step(),
        name: "every step".into(),
        paint: Some(ink_viewport::paint::Paint { f: every_step(), roots: [-1, 40, 41, -1, 42, -1], cells: None }),
        own: vec![every_step()],
        first,
    };
    let parts = Moving { t0: 0.0, t1: 1.0, parts: vec![part(0, 0), part(1, 2)], grids, boxed: vec![] };
    let text = parts.wgsl();
    assert!(text.contains("grid_value(0u") && text.contains("fn paint1(") && text.contains("case 3u"), "{text}");
    use ink_viewport::shapes::Cross;
    for march in [Cross::Quick, Cross::Proof, Cross::Sampling] {
        for (name, own) in [
            ("eye", eye.as_str()),
            ("sheets", include_str!("../src/lit/sheets.wgsl")),
            ("lamp", include_str!("../src/lit/lamp.wgsl")),
            ("shade", include_str!("../src/lit/shade.wgsl")),
        ] {
            translates(&format!("lit {name}, with parts drawn from their formula, {march:?}"), &ink_viewport::frame::lit_changing_for(false, own, Some(&text), march));
        }
        let ids = parts.ids();
        let clear = parts.wgsl_clear(&ink_viewport::shapes::Group { code: ids.clone(), mine: ids }, &[1]);
        assert!(clear.contains("fn paint1(") && !clear.contains("fn paint0("), "{clear}");
        translates(
            &format!("lit sheets, every formula and a clear part's paint, {march:?}"),
            &ink_viewport::frame::lit_changing_for(false, include_str!("../src/lit/sheets.wgsl"), Some(&clear), march),
        );
    }
    translates("ao with compiled formulas", &ink_viewport::frame::lit_changing_for(false, include_str!("../src/lit/ao.wgsl"), Some(&text), Cross::Sampling));
    for (name, own) in [("eye", eye.as_str()), ("lamp", include_str!("../src/lit/lamp.wgsl")), ("between", "")] {
        let t = ink_viewport::frame::lit_parked(false, own);
        assert!(!t.contains("changing_value"), "the walk of the formula pass holds a formula");
        translates(&format!("formula pass, {name}"), &t);
    }
    for march in [Cross::Quick, Cross::Proof, Cross::Sampling] {
        for stage in [0, 1] {
            translates(&format!("formula pass, march {march:?} stage {stage}"), &ink_viewport::frame::lit_formula_march(false, &text, march, stage));
        }
    }
    // (The browser's alone, web/src/shaders.ts: which boxes of a part in windows hold any of it, and the walks that pass the rest.)
    let windowed = Moving { parts: parts.parts.iter().map(|p| MovingPart { bodies: vec![p.body; 2], ..p.clone() }).collect(), ..parts.clone() };
    assert!(parts.wgsl_ranges().is_none(), "a part always in the same boxes");
    let ranges = windowed.wgsl_ranges().unwrap();
    // (Each part's whole formula, 0 and 2, as one text: they are of one shape, and read other moments.)
    assert!(ranges.contains("fn changing0_ranged(") && !ranges.contains("fn changing1_ranged(") && ranges.contains("ranged_moment(at + "), "{ranges}");
    assert!(ranges.contains("array<u32, ") && ranges.contains(">(0u, 0u, 6u, 2u, 0u, "), "{ranges}");
    // (Two hundred parts of a shape: one text, and a table past what WGSL promises an array, in as many as that takes.)
    let many = Moving { parts: (0..200).map(|k| MovingPart { bodies: vec![k; 2], own: vec![], paint: None, ..part(k, k) }).collect(), ..parts.clone() };
    let many = many.wgsl_ranges().unwrap();
    assert!(!many.contains("fn changing1_ranged("));
    let tables: Vec<usize> = many.lines().filter(|l| l.starts_with("const RANGED")).map(|l| l.rsplit_once('(').unwrap().1.split(", ").count()).collect();
    assert!(tables.len() > 1 && tables.iter().all(|&n| n <= 2047), "{tables:?}");
    assert!(!ranges.contains("fn changing_value") && !ranges.contains("_drange("));
    let (before, rounds) = ranges.split_once("fn iv_round(").unwrap();
    let ranges = before.to_owned() + rounds.split_once("\n}\n").unwrap().1;
    let (before, rounds) = many.split_once("fn iv_round(").unwrap();
    let many = before.to_owned() + rounds.split_once("\n}\n").unwrap().1;
    let of = |own: &str| ink_viewport::frame::cut(own, &["//LIVE:"]);
    for (name, ranges) in [("a few parts", &ranges), ("two hundred", &many)] {
        let asks = [
            first_hit(&Switches::default()).as_str(),
            include_str!("../src/lit/common.wgsl"),
            include_str!("../src/lit/formula_walk.wgsl"),
            include_str!("../src/lit/formula_live.wgsl"),
            ranges,
            "fn ranged_mine(k: u32) -> bool {\n  return true;\n}\n",
        ]
        .concat();
        translates(&format!("which boxes hold any of a part now, {name}"), &of(&asks));
    }
    for (name, own) in [("eye", eye.as_str()), ("lamp", include_str!("../src/lit/lamp.wgsl"))] {
        let walk = ink_viewport::frame::lit_parked(false, own);
        let passes = of(&walk);
        assert!(passes.contains("  var live = f_live(") && !walk.lines().any(|l| l.contains("f_live(") && !l.starts_with("//LIVE:")));
        translates(&format!("formula pass, {name}, past the boxes that hold none of the part"), &passes);
    }
    let s = Switches { entry: true, changing: true, ..Default::default() };
    for last in [false, true] {
        let k = format!("const K_GROUP: u32 = 1u;\nconst K_LAST: bool = {last};\n");
        translates("first hit, with parts drawn from their formula", &(first_hit(&s) + &k + &ink_viewport::frame::compiled(&text)));
    }
    let groups = parts.groups(40, 4096, ink_viewport::shapes::Held::Ranged).unwrap();
    assert!(groups.len() > 1, "{groups:?}");
    for (k, g) in groups.iter().enumerate() {
        let t = parts.wgsl_group(g);
        for stage in [0, 1] {
            translates("formula pass of a group", &ink_viewport::frame::lit_formula_march(false, &t, Cross::Proof, stage));
        }
        translates("binned formula pass of a group", &ink_viewport::frame::lit_formula_march_group(Default::default(), &t, Cross::Proof, 0, Some(k as u32)));
    }
    // (A stage-0 march of several groups' shaders: its boxes binned by group, each shader given its own.)
    let mines: Vec<Vec<u32>> = groups.iter().map(|g| g.mine.clone()).collect();
    let bins = ink_viewport::shapes::formula_group_wgsl(&mines).expect("several groups, binned");
    let cases: Vec<Vec<String>> =
        bins.lines().filter_map(|l| l.trim().strip_prefix("case ")).map(|l| l.split(':').next().unwrap().split(", ").map(str::to_owned).collect()).collect();
    let marked: Vec<Vec<String>> = mines.iter().filter(|m| !m.is_empty()).map(|m| m.iter().map(|id| format!("{id}u")).collect()).collect();
    assert_eq!(cases, marked, "each group's formulas, its case: {bins}");
    for geo_hi in [false, true] {
        translates("binning a march's boxes by group", &ink_viewport::frame::lit_formula_bin_with(ink_viewport::frame::Build::new(false, geo_hi), &bins));
    }
    assert!(ink_viewport::shapes::formula_group_wgsl(&mines[..1]).is_none(), "one group: nothing to bin");
    assert!(ink_viewport::shapes::formula_group_wgsl(&[mines[0].clone(), mines[0].clone()]).is_none(), "a formula two groups mark");
    // (The browser bundle's groups: value and slope only, for the sampling march.)
    for g in parts.groups(ink_viewport::shapes::SAMPLED_GROUP_STEPS, 4096, ink_viewport::shapes::Held::Sampled).unwrap().iter().chain([&Default::default()]) {
        let t = parts.wgsl_sampled(g);
        assert!(!t.contains("fn changing_range") && !t.contains("_drange(") && !t.contains("_err(") && t.len() < parts.wgsl_group(g).len());
        translates("sampling formula pass of a group", &ink_viewport::frame::lit_formula_march(false, &t, Cross::Sampling, 0));
        translates("lit sheets of a sampled group", &ink_viewport::frame::lit_changing_for(false, include_str!("../src/lit/sheets.wgsl"), Some(&t), Cross::Sampling));
    }
    for geo_hi in [false, true] {
        for (name, text) in lit_passes_hi(false, geo_hi).into_iter().chain(lit_passes_hi(true, geo_hi)) {
            translates(&format!("lit: {name}, geo_hi {geo_hi}"), &text);
        }
    }
    use ink_viewport::interp::Text;
    let kinds = [
        Text::default(),
        Text { wide: true, ..Text::default() },
        Text { wide: true, slots: 256, slope_slots: 256, paint_wide: true, ..Text::default() },
        Text { wide: true, slots: 4096, slope_slots: 0, ..Text::default() },
        Text { wide: true, slots: 4096, slope_slots: 4096, paint_wide: true, ..Text::default() },
        // (The browser's `shade_paint`'s: `Text::shade_paint`.)
        Text { paint_regs: 16, ..Text::default() }.shade_paint(),
        Text { wide: true, slots: 64, paint_wide: true, paint_regs: 24, paint_slots: 64, paint_grids: true, ..Text::default() }.shade_paint(),
    ];
    for wide in kinds {
        let interp = ink_viewport::interp::wgsl(wide);
        translates(
            &format!("ao with interpreted formulas ({wide:?})"),
            &ink_viewport::frame::lit_changing_for(false, include_str!("../src/lit/ao.wgsl"), Some(interp), Cross::Sampling),
        );
        for stage in [0, 1] {
            translates(&format!("interpreted ({wide:?}): formula pass, stage {stage}"), &ink_viewport::frame::lit_formula_march(false, interp, Cross::Sampling, stage));
        }
        let hybrid = ink_viewport::interp::wgsl_mine(wide, &[0, 7]);
        translates(&format!("interpreted beside groups ({wide:?})"), &ink_viewport::frame::lit_formula_march(false, &hybrid, Cross::Sampling, 0));
        for (name, own) in [
            ("eye", eye.as_str()),
            ("sheets", include_str!("../src/lit/sheets.wgsl")),
            ("lamp", include_str!("../src/lit/lamp.wgsl")),
            ("shade", include_str!("../src/lit/shade.wgsl")),
        ] {
            translates(&format!("interpreted ({wide:?}): lit {name}"), &ink_viewport::frame::lit_changing_for(false, own, Some(interp), Cross::Sampling));
        }
    }
    // Storage-backed spill slots (`//VS:`, binding 51 `fspill`): keeps per-thread private scratch
    // at zero on Vulkan/Metal so `unload` reclaims GPU memory cleanly.
    for wide in [
        Text { wide: false, slots: 4096, slope_slots: 4096, spill_buf: true, ..Text::default() },
        Text { wide: true, slots: 4096, slope_slots: 4096, spill_buf: true, ..Text::default() },
    ] {
        let interp = ink_viewport::interp::wgsl(wide);
        assert!(interp.lines().any(|l| l.trim_start().starts_with("@group(0) @binding(51)")), "spill_buf must emit binding 51");
        for stage in [0, 1] {
            translates(&format!("spill_buf ({wide:?}): formula pass, stage {stage}"), &ink_viewport::frame::lit_formula_march(false, interp, Cross::Sampling, stage));
        }
        translates(
            &format!("spill_buf ({wide:?}): lit sheets"),
            &ink_viewport::frame::lit_changing_for(false, include_str!("../src/lit/sheets.wgsl"), Some(interp), Cross::Sampling),
        );
    }
    // Parked moving `lamp_half` (`lamp_fast` in lit/mod.rs) does not read `todo` (binding 41):
    // verify the exact bindings used match what `Passes::new` binds for both `lamp.wgsl` and `lamp_fast_text()`.
    for (label, own, has_seeds) in [("lamp", include_str!("../src/lit/lamp.wgsl").to_string(), false), ("lamp_fast", ink_viewport::frame::lamp_fast_text(), true)] {
        for geo_hi in [false, true] {
            let text = ink_viewport::frame::lit_moving_parked_with(ink_viewport::frame::Build::new(false, geo_hi), &own);
            translates(&format!("moving parked {label}, geo_hi {geo_hi}"), &text);
            let module = naga::front::wgsl::parse_str(&text).unwrap();
            let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(&module).unwrap();
            let (k, _) = module.entry_points.iter().enumerate().find(|(_, e)| e.name == "lamp_half").expect("lamp_half entry");
            let ep = info.get_entry_point(k);
            let mut bindings: Vec<u32> = module.global_variables.iter().filter(|(h, _)| !ep[*h].is_empty()).filter_map(|(_, g)| g.binding.map(|b| b.binding)).collect();
            bindings.sort_unstable();
            let mut expected: Vec<u32> = vec![0, 1, 2, 4, 7, 20, 21, 40, 42, 49, 50, 52];
            if geo_hi {
                expected.push(5);
            }
            if has_seeds {
                expected.push(32);
            }
            expected.sort_unstable();
            assert_eq!(bindings, expected, "moving parked {label} (geo_hi={geo_hi}) bindings must match Passes::new (no unused `todo` 41)");
        }
    }
    let (storage, group) = *MOST.lock().unwrap();
    eprintln!("the most storage buffers a pass binds: {storage}; workgroup memory: {group} bytes");
    let need = ink_viewport::Gpu::needed_limits();
    assert!(storage <= need.max_storage_buffers_per_shader_stage && group <= need.max_compute_workgroup_storage_size, "{storage} {group}: {need:?}");
}

fn every_step() -> ink_viewport::compiled::Changing {
    use ink_viewport::compiled::{Changing, Step};
    let s = |op, a, b, c, v| Step { op, a, b, c, v };
    let mut code = vec![s(1, 0, 0, 0, 0.0), s(2, 0, 0, 0, 0.0), s(3, 0, 0, 0, 0.0), s(4, 0, 0, 0, 0.0), s(0, 0, 0, 0, 0.5)];
    let mut v = 0u32;
    for op in 5..=24u32 {
        let n = code.len() as u32;
        code.push(match op {
            5..=14 => s(op, 3, 0, 0, 0.0),
            15..=23 => s(op, 3, 4, 0, 0.0),
            _ => s(op, 3, 4, 3, 0.0),
        });
        let m = n;
        let n = code.len() as u32;
        code.push(match op {
            5..=14 => s(op, v, 0, 0, 0.0),
            15..=23 => s(op, v, m, 0, 0.0),
            _ => s(op, v, m, 1, 0.0),
        });
        v = n;
        let n = code.len() as u32;
        code.push(s(15, v, 2, 0, 0.0));
        v = n;
    }
    let n = code.len() as u32;
    code.push(s(25, 0, 1, v, 0.0));
    code.push(s(25, 0, n, 2, 3.0));
    code.push(s(15, n, n + 1, 0, 0.0));
    let grids = std::sync::Arc::new(vec![ink_viewport::grids::Grid::new([0.0; 3], 0.5, [2, 2, 2], vec![0.0; 8])]);
    Changing::read(code, grids).unwrap()
}

#[test]
fn a_formula_whose_first_step_is_time_is_made_shader_code() {
    let eye = ink_viewport::frame::eye_text();
    use ink_viewport::compiled::{Changing, Step};
    use ink_viewport::shapes::{Moving, MovingPart};
    let s = |op, a, b, c| Step { op, a, b, c, v: 0.0 };
    let f = Changing::new(vec![s(4, 0, 0, 0), s(11, 0, 0, 0), s(1, 0, 0, 0), s(17, 1, 2, 0)]);
    assert_eq!(f.frontier, vec![1]);
    assert!((f.at(0.3, [2.0, 0.0, 0.0]) - 2.0 * 0.3f64.sin()).abs() < 1e-12);
    let part = MovingPart { body: 0, bodies: vec![0], formula: f, name: "time first".into(), paint: None, own: vec![], first: 0 };
    let parts = Moving { t0: 0.0, t1: 1.0, parts: vec![part], grids: Default::default(), boxed: vec![] };
    let text = parts.wgsl();
    for (name, own) in [("eye", eye.as_str()), ("lamp", include_str!("../src/lit/lamp.wgsl"))] {
        translates(&format!("lit {name}, a formula whose first step is t"), &ink_viewport::frame::lit_changing(false, own, Some(&text)));
    }
}

#[test]
fn the_bounds_and_a_formula_translate_alone() {
    use ink_viewport::compiled::{Changing, Step};
    let s = |op, a, b, c, v| Step { op, a, b, c, v };
    let mut code = vec![s(1, 0, 0, 0, 0.0), s(0, 0, 0, 0, -0.3)];
    for op in 5..=24u32 {
        let k = code.len() as u32 - 1;
        code.push(match op {
            5..=14 => s(op, 1, 0, 0, 0.0),
            15..=23 => s(op, k, 1, 0, 0.0),
            _ => s(op, 1, k, 1, 0.0),
        });
        let k = code.len() as u32 - 1;
        code.push(s(15, 0, k, 0, 0.0));
    }
    let neg = Changing::new(code);
    let text = format!(
        "@group(0) @binding(0) var<storage, read> prg: array<u32>;\n@group(0) @binding(1) var<storage, read_write> out: array<vec4f>;\nfn geo_word(i: u32) -> u32 {{ return prg[i]; }}\nfn fence_word() -> u32 {{ return prg[0]; }}\n{}{}\n\
         @compute @workgroup_size(1) fn main() {{\n  let p = vec3f(0.5);\n  out[0] = vec4f(neg_err(p, p, 1u), neg_range(p.xy, p.xy, p.xy, 1u));\n  out[1] = neg_drange(p.xy, p.xy, p.xy, p, 1u);\n}}\n",
        ink_viewport::compiled::PRELUDE,
        neg.wgsl("neg", &|_| "0.0".into())
    );
    translates("negative constants", &text);
    let f = every_step();
    let moment = f.moment(0.5);
    let text = format!(
        "@group(0) @binding(0) var<storage, read> prg: array<u32>;\n@group(0) @binding(1) var<storage, read_write> out: array<vec4f>;\nfn geo_word(i: u32) -> u32 {{ return prg[i]; }}\nfn fence_word() -> u32 {{ return prg[0]; }}\n{}{}{}\n\
         @compute @workgroup_size(1) fn main() {{\n  let p = vec3f(0.5);\n  out[0] = vec4f(part_err(p, p, 1u), part_range(p.xy, p.xy, p.xy, 1u));\n  out[1] = part_drange(p.xy, p.xy, p.xy, p, 1u) + vec4f(dr_jump);\n}}\n",
        ink_viewport::compiled::PRELUDE,
        ink_viewport::grids::wgsl(1),
        f.wgsl("part", &|k| format!("{:?}", moment[k]))
    );
    translates("the bounds and a formula", &text);
}

/// The browser's own passes, read as they are (web/src: no marks to cut), for Vulkan, Metal and DX12 too.
#[test]
fn the_browsers_display_passes_translate() {
    for (name, text) in [
        ("display", include_str!("../web/src/display.wgsl")),
        ("ao filter", include_str!("../web/src/ao_filter.wgsl")),
        ("blit", include_str!("../web/src/blit.wgsl")),
        ("native sim_overlay", ink_viewport::viewer::sim_overlay::SIM_OVERLAY_WGSL),
        ("native polylines", ink_viewport::viewer::sim_overlay::POLYLINES_WGSL),
        ("native colorbar", ink_viewport::viewer::colorbar::COLORBAR_WGSL),
        ("web sim_scalar", include_str!("../web/src/sim_scalar.wgsl")),
        ("web sim_overlay", include_str!("../web/src/sim_overlay.wgsl")),
        ("web polylines", include_str!("../web/src/polylines.wgsl")),
    ] {
        translates(name, text);
    }
}

/// A picture drawn without cast shadows runs no lamp pass (the browser's `performance` quality), so
/// the lamp's byte stays 0. shade.wgsl takes that 0 for shadow only where shadows are drawn; an
/// overlay that took it so always drew its whole scalar field as in shadow, near black.
#[test]
fn an_overlay_is_in_shadow_only_where_shadows_are_drawn() {
    let guard = "(lit.flags & SHADOW) != 0u && (direct == 0u || direct == 3u)";
    for (name, text) in [
        ("shade.wgsl", include_str!("../src/lit/shade.wgsl")),
        ("native sim_overlay", ink_viewport::viewer::sim_overlay::SIM_OVERLAY_WGSL),
        ("web sim_scalar", include_str!("../web/src/sim_scalar.wgsl")),
    ] {
        assert!(text.contains(guard), "{name} reads the lamp's byte without asking whether shadows are drawn");
    }
}

/// `sheets.wgsl` sets `VEIL_EXIT` (bit 29) on `Veil.front_inst` when the nearest face leaves
/// material so sliced ghosted flow overlays can tell cut metal from an open bore; every reader of
/// `front_inst` must mask it alongside `UNSURE_HIT`, and both native and browser flow shaders must
/// honour it.
#[test]
fn veil_exit_bit_is_masked_by_readers_and_used_by_flow_overlays() {
    for (name, text) in [
        ("lit/shade.wgsl", include_str!("../src/lit/shade.wgsl")),
        ("viewer/shade.wgsl", include_str!("../src/viewer/shade.wgsl")),
        ("viewer/show.wgsl", include_str!("../src/viewer/show.wgsl")),
        ("viewer/draw.rs", include_str!("../src/viewer/draw.rs")),
        ("web/display.wgsl", include_str!("../web/src/display.wgsl")),
    ] {
        assert!(text.contains("VEIL_EXIT"), "{name} reads Veil.front_inst without masking VEIL_EXIT");
    }
    for (name, text) in [
        ("native sim_overlay", ink_viewport::viewer::sim_overlay::SIM_OVERLAY_WGSL),
        ("native polylines", ink_viewport::viewer::sim_overlay::POLYLINES_WGSL),
        ("web sim_scalar", include_str!("../web/src/sim_scalar.wgsl")),
        ("web polylines", include_str!("../web/src/polylines.wgsl")),
    ] {
        assert!(text.contains("VEIL_EXIT"), "{name} does not check VEIL_EXIT for ghosted sliced flow trim");
    }
}

/// A driver compiles the clear walls' whole walk again for each call of `sheets_pixel`: with two in
/// the marching `sheets`, an L4 new to a 1,155-body robot took 101 s over that entry, and 32 s with one.
#[test]
fn each_clear_walls_entry_calls_its_pixel_once() {
    let own = include_str!("../src/lit/sheets.wgsl");
    for marks in [&["//N:", "//NX:"][..], &["//N:", "//X:"], &["//N:", "//K:", "//X:"], &["//N:", "//K:", "//M:", "//NX:"]] {
        let text = ink_viewport::frame::cut(own, marks);
        let live: Vec<&str> = text.lines().filter(|l| !l.trim_start().starts_with("//")).collect();
        let entries: Vec<usize> = (0..live.len()).filter(|&at| live[at].trim_start().starts_with("@compute")).collect();
        assert!(entries.len() >= 2, "{marks:?}: {entries:?}");
        for at in entries {
            // (An entry ends at the brace under its own first column: a cut line keeps its mark's space.)
            let end = live[at].replace("@compute", "}");
            let end = &end[..end.find('}').unwrap() + 1];
            let calls = live[at..].iter().take_while(|l| **l != end).filter(|l| l.contains("sheets_pixel(")).count();
            assert_eq!(calls, 1, "{marks:?}: {}", live[at + 1]);
        }
    }
}

#[test]
fn an_ink_file_opened_directly_translates() {
    let eye = ink_viewport::frame::eye_text();
    use ink_viewport::shapes::Cross;
    for name in ["assembly.ink", "moving.ink"] {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink").join(name);
        let o = ink_viewport::ink_open::open(&path, &ink_viewport::ink_open::Options { seconds: 0.0, boxes: 0, grid: 100.0, ..Default::default() }).unwrap();
        let (mut s, _, _) = o.scene().unwrap();
        // (Every formula, as if a box named each: groups leave out those none names.)
        std::sync::Arc::get_mut(s.moving.as_mut().unwrap()).unwrap().boxed.clear();
        let (groups, quick, plain) = ink_viewport::lit::formula_texts(&s).unwrap();
        assert!(!groups.is_empty() && !quick.is_empty(), "{name}: no formula groups");
        for (k, t) in groups.iter().enumerate() {
            for march in [Cross::Quick, Cross::Proof] {
                for stage in [0, 1] {
                    translates(&format!("{name}: formula group {k}, {march:?} stage {stage}"), &ink_viewport::frame::lit_formula_march(false, t, march, stage));
                }
            }
        }
        for (k, t) in quick.iter().enumerate() {
            for stage in [0, 1] {
                translates(&format!("{name}: sampling group {k}, stage {stage}"), &ink_viewport::frame::lit_formula_march(false, t, Cross::Sampling, stage));
            }
        }
        translates(&format!("{name}: settling"), &ink_viewport::frame::lit_formula_march(false, &plain, Cross::Quick, 0));
        let changing = s.changing_wgsl();
        for (pass, own) in [
            ("eye", eye.as_str()),
            ("sheets", include_str!("../src/lit/sheets.wgsl")),
            ("lamp", include_str!("../src/lit/lamp.wgsl")),
            ("shade", include_str!("../src/lit/shade.wgsl")),
        ] {
            translates(&format!("{name}: lit {pass}"), &ink_viewport::frame::lit_changing_for(false, own, Some(&changing), Cross::Sampling));
        }
        if name == "assembly.ink" {
            assert!(changing.contains("fn paint"), "the plate's paint is made shader code");
        }
    }
}
