use super::buffers::upload_geo_hi;
use super::compile::{GROUND_CAST_B, PROOF_OVER_BUDGET, Parallel, Sheets, Texts, formula_bin, geo_bindings, prep_threads};
use super::dispatch::sum_unsure_groups;
use super::prep::{Inbox, Received, Workers, compiling, receive};
use super::{MOVING_ROUNDS, PREP_THREADS, Passes, ROUNDS_SEEN, RoundsUsed};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::mpsc::{RecvError, TryRecvError};

fn test_gpu() -> Option<(wgpu::Device, wgpu::Queue)> {
    let desc = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
        eprintln!("SKIPPED: no GPU here");
        return None;
    };
    Some(pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor { required_limits: adapter.limits(), ..Default::default() })).unwrap())
}

#[test]
fn native_upgrade_is_bounded_by_formula_count_and_steps() {
    use crate::compiled::{Changing, Step};
    use crate::shapes::{Moving, MovingPart, SPEED_UP_FORMULAS, SPEED_UP_STEPS};

    let x = Step { op: 1, a: 0, b: 0, c: 0, v: 0.0 };
    let small = Changing::new(vec![x]);
    let part = MovingPart { body: 0, bodies: vec![0], formula: small.clone(), name: "body".into(), paint: None, own: vec![small.clone(); SPEED_UP_FORMULAS - 1], first: 0 };
    let mut moving = Moving { t0: 0.0, t1: 1.0, parts: vec![part], grids: Default::default(), boxed: vec![] };
    assert!(moving.can_speed_up(crate::shapes::Held::Sampled));
    moving.parts[0].own.push(small);
    assert!(!moving.can_speed_up(crate::shapes::Held::Sampled));

    let mut code = vec![x];
    code.extend((1..SPEED_UP_STEPS / 2).map(|i| Step { op: 15, a: i as u32 - 1, ..x }));
    let large = Changing::new(code);
    let part = &mut moving.parts[0];
    part.formula = large.clone();
    part.own = vec![large.clone()];
    assert!(moving.can_speed_up(crate::shapes::Held::Sampled));
    moving.parts[0].own.push(large);
    assert!(!moving.can_speed_up(crate::shapes::Held::Sampled));
}

#[test]
fn partial_refit_keeps_both_sampling_shaders_bounded() {
    use crate::compiled::{Changing, Step};
    use crate::shapes::{Moving, MovingPart, NATIVE_VARIANTS, SPEED_UP_FORMULAS};

    let shaders = |extra: usize| {
        let f = Changing::new(vec![Step { op: 1, a: 0, b: 0, c: 0, v: 0.0 }]);
        let part = MovingPart { body: 0, bodies: vec![0], formula: f.clone(), name: "body".into(), paint: None, own: vec![f; NATIVE_VARIANTS + extra], first: 0 };
        let moving = Moving { t0: 0.0, t1: 1.0, parts: vec![part], grids: Default::default(), boxed: vec![] };
        let hybrid = Some((moving.interpreted(), Default::default()));
        let texts = Texts { moving: moving.into(), interp: true, text: Default::default(), hybrid, ranged: Default::default(), quick: Default::default() };
        texts.quick().unwrap().clone()
    };
    let small = shaders(SPEED_UP_FORMULAS + 1);
    let large = shaders(32_768);
    assert_eq!(large.len(), 2);
    assert!(large[0].contains("fn changing0_slope(") && !large[0].contains("fn changing_range("));
    // The interpreter must reject exactly the native formulas, including the whole body.
    let native = (0..=NATIVE_VARIANTS).map(|j| format!("{j}u")).collect::<Vec<_>>().join(", ");
    assert!(large[1].contains(&format!("case {native}: {{ return false; }}")));
    assert!(large[1].contains("default: { return true; }"));
    assert_eq!(small.iter().map(String::len).collect::<Vec<_>>(), large.iter().map(String::len).collect::<Vec<_>>());
}

#[test]
fn an_over_budget_model_samples_its_largest_formulas_interpreted() {
    use crate::shapes::{Cross, March, NATIVE_VARIANTS, SPEED_UP_FORMULAS};

    let _gpu = crate::gpu_test_lock();
    let Some((device, queue)) = test_gpu() else {
        return;
    };
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink/assembly.ink");
    let mut o = crate::ink_open::open(&path, &crate::ink_open::Options { seconds: 0.0, boxes: 0, grid: 10.0, fit: false, ..Default::default() }).unwrap();
    let part = &mut o.shapes.parts[0];
    part.own.resize(SPEED_UP_FORMULAS, part.formula.clone());
    let (mut s, tables, _) = o.scene().unwrap();
    // (Every variant named by a box, as if each were.)
    std::sync::Arc::get_mut(s.moving.as_mut().unwrap()).unwrap().boxed.clear();
    assert!(s.interp.is_ok() && tables.clear_instances > 0);
    for start in [March::Sampling, March::Proving] {
        let mut passes = Passes::new_as(&device, &queue, &s, &tables, 64 * 64, 0, false, start, true).unwrap();
        assert_eq!(passes.needs_preparation(March::Proving), start == March::Sampling);
        passes.prepare(&device, March::Proving);
        assert!(!passes.set_march(&device, March::Proving));
        assert!(passes.poll(&device, false).is_none());
        assert!(passes.interpreted() && passes.preparing().is_none() && passes.wanted().is_none());
        assert_eq!(passes.march(), Some(March::Sampling));
        assert_eq!(passes.prep_failed, Some(March::Proving));
        assert_eq!(passes.take_notes(), [PROOF_OVER_BUDGET]);
        assert!(passes.workers.handles.is_empty());
        let texts = passes.formula.as_ref().unwrap().texts.clone();
        assert!(texts.quick.get().is_none() && texts.ranged.get().is_none());
        assert!(passes.sheet_texts.as_ref().unwrap().compiled.get().is_none());
        // Sped up, the variants past the native ones stay on the interpreter.
        passes.speed_up(&device);
        assert!(passes.poll(&device, true).is_some_and(|p| p.faster) && !passes.interpreted());
        let (ids, _) = texts.hybrid.as_ref().unwrap();
        assert_eq!(ids.len(), SPEED_UP_FORMULAS - NATIVE_VARIANTS);
        let quick = texts.quick.get().unwrap().as_ref().unwrap();
        assert!(quick.last().unwrap().contains(&format!("case {}u, ", ids[0])), "the interpreter marches its own");
        assert!(quick[..quick.len() - 1].iter().all(|t| !t.contains(&format!("changing{}(", ids[0]))));
        let f = passes.formula.as_ref().unwrap();
        let m = f.marches.iter().find(|m| m.stage == (Cross::Sampling, 0)).unwrap();
        assert_eq!(m.passes.len(), quick.len());
        // (Several groups' shaders: each marches its group's boxes alone.)
        assert_eq!(m.bin.is_some(), formula_bin() && (2..=crate::frame::F_MAX_GROUPS).contains(&quick.len()), "{} shaders", quick.len());
        assert_eq!(f.normals.len(), quick.len());
    }
}

#[test]
fn letting_go_stops_and_joins_the_making_threads() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};
    let mut w = Workers::default();
    let ended = Arc::new(AtomicU32::new(0));
    for _ in 0..3 {
        let ended = ended.clone();
        w.spawn("test shaders", move |stop| {
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
            ended.fetch_add(1, Ordering::SeqCst);
        });
    }
    w.spawn("test shaders", |_| {});
    while !w.handles.iter().any(|h| h.is_finished()) {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    w.reap();
    assert_eq!(w.handles.len(), 3, "the ended thread joined, the others kept");
    assert_eq!(ended.load(Ordering::SeqCst), 0);
    drop(w);
    assert_eq!(ended.load(Ordering::SeqCst), 3, "a thread still running after the drop");
}

#[test]
fn opengl_makes_shaders_on_the_asking_thread() {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
    desc.backends = wgpu::Backends::GL;
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
        eprintln!("SKIPPED: no OpenGL here");
        return;
    };
    // (A driver can offer OpenGL and then lose every device it is asked for.)
    let Ok((device, _queue)) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor { required_limits: adapter.limits(), ..Default::default() })) else {
        eprintln!("SKIPPED: OpenGL gives no device here");
        return;
    };
    let here = std::thread::current().id();
    let ran = std::sync::Mutex::new(Vec::new());
    let mut par = Parallel::new();
    for _ in 0..8 {
        par.push(|| ran.lock().unwrap().push(std::thread::current().id()));
    }
    par.run(&device).unwrap();
    assert_eq!(ran.into_inner().unwrap(), [here; 8]);
}

#[test]
fn shaders_are_made_a_few_at_a_time() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let (now, most, made) = (AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0));
    let go = AtomicBool::new(false);
    std::thread::scope(|sc| {
        for _ in 0..8 {
            sc.spawn(|| {
                for _ in 0..4 {
                    let _place = compiling(&go).unwrap();
                    most.fetch_max(now.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                    std::thread::sleep(std::time::Duration::from_millis(2));
                    now.fetch_sub(1, Ordering::SeqCst);
                    made.fetch_add(1, Ordering::SeqCst);
                }
            });
        }
    });
    let most = most.into_inner();
    assert!(made.into_inner() == 32 && most >= 1 && most <= prep_threads() && prep_threads() <= PREP_THREADS.max(1), "{most} at once");
    let stop = AtomicBool::new(true);
    assert!(compiling(&stop).is_none());
}

#[test]
fn the_clear_walls_pass_marches_every_formula_with_the_march_asked() {
    use crate::shapes::Cross;
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink/assembly.ink");
    let o = crate::ink_open::open(&path, &crate::ink_open::Options { seconds: 0.0, boxes: 0, grid: 100.0, fit: false, ..Default::default() }).unwrap();
    let (s, tables, _) = o.scene().unwrap();
    let m = s.moving.as_ref().unwrap();
    let clear = |k: usize| s.inst_body.iter().enumerate().any(|(i, &b)| b == m.parts[k].body && tables.irec[i][0] & 1 == 1);
    assert!((0..m.parts.len()).any(clear) && !(0..m.parts.len()).all(clear), "a clear part and others");
    assert!(s.interp.is_ok(), "{:?}", s.interp);
    for interp in [None, Some(crate::interp::wgsl(s.interp_text))] {
        let texts = std::sync::Arc::new(Texts::new(&s, interp.is_some()).unwrap());
        let t = Sheets::of_model(&s, &tables, true, interp, texts).expect("boxes to march");
        if let Some(interp) = interp {
            assert!(!t.same(Cross::Sampling, Cross::Quick));
            assert_eq!(t.of(Cross::Sampling), (interp.as_str(), Cross::Sampling));
            assert!(t.compiled.get().is_none(), "sampling needs only the interpreter");
        }
        let mine = t.compiled().split("fn changing_mine(k: u32) -> bool {").nth(1).unwrap().split("default").next().unwrap();
        let named: Vec<&str> = mine.split("case ").nth(1).unwrap_or("").split(':').next().unwrap().split(", ").collect();
        for id in m.ids() {
            assert!(named.contains(&format!("{id}u").as_str()), "interpreted {}: formula {id} not marched by the clear walls' pass: {named:?}", interp.is_some());
        }
        for c in [Cross::Quick, Cross::Proof] {
            assert_eq!(t.of(c), (t.compiled(), c), "interpreted {}: the clear walls' {c:?} round not that march", interp.is_some());
        }
        let sampled = interp.map_or(t.compiled(), |i| i.as_str());
        assert_eq!(t.of(Cross::Sampling), (sampled, Cross::Sampling));
        assert!(!t.same(Cross::Sampling, Cross::Quick) && !t.same(Cross::Quick, Cross::Proof));
    }
}

#[test]
fn letting_go_of_the_passes_leaves_no_thread_making_shaders() {
    let _gpu = crate::gpu_test_lock();
    let Some((device, queue)) = test_gpu() else {
        return;
    };
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink/assembly.ink");
    let o = crate::ink_open::open(&path, &crate::ink_open::Options { seconds: 0.0, boxes: 0, grid: 100.0, fit: false, ..Default::default() }).unwrap();
    let (s, tables, _) = o.scene().unwrap();
    let mut passes = Passes::new_for(&device, &queue, &s, &tables, 64 * 64, false, crate::shapes::March::Sampling).unwrap();
    assert!(!passes.set_march(&device, crate::shapes::March::Proving), "made off the caller's thread");
    assert_eq!(passes.workers.handles.len(), 1);
    let held = std::sync::Arc::downgrade(&passes.formula.as_ref().unwrap().texts);
    let stop = passes.workers.stop.clone();
    drop(passes);
    assert!(stop.load(std::sync::atomic::Ordering::Relaxed), "the making not told to stop");
    assert!(held.upgrade().is_none(), "a thread making shaders outlived the passes");
}

#[test]
fn a_model_of_paint_alone_makes_no_formula_pass() {
    let _gpu = crate::gpu_test_lock();
    let Some((device, queue)) = test_gpu() else {
        return;
    };
    let dir = std::env::temp_dir().join(format!("wfh-paint-alone-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("painted.ink");
    std::fs::write(
        &file,
        "(import \"std\")\n(body block (shape (box 10 10 10))\n  (attr color (mix (vec 1 0 0) (vec 0 0 1) (clamp (+ 0.5 (/ x 4)) 0 1))))\n\
         (body twin (shape (sphere 5)) (attr color \"#00FF00\"))\n(assembly root (instance block block) (instance twin twin (at (move 14 0 0))))\n",
    )
    .unwrap();
    let o = crate::ink_open::open(&file, &crate::ink_open::Options { seconds: 0.0, fit_seconds: 0.0, ..Default::default() }).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(o.fit.bodies, 2, "every body fitted: {:?}", o.fit);
    let (s, tables, _) = o.scene().unwrap();
    let m = s.moving.as_ref().expect("the block's paint is a part's");
    assert!(m.parts.iter().all(|p| p.bodies.is_empty()) && m.parts.iter().any(|p| p.paint.is_some()), "parts of paint alone");
    assert_eq!(s.marched, 0, "a block and a ball: every fitted box solved");
    let passes = Passes::new_for(&device, &queue, &s, &tables, 64 * 64, false, crate::shapes::March::Sampling).unwrap();
    assert!(!passes.formula_pass(), "no formula pass for a model of paint alone");
    assert_eq!((passes.formula_groups(), passes.march(), passes.most_pixels()), (0, None, None));
    // OpenGL compiles the clear walls in sequence with the six other passes. Other backends wait for a ghost.
    let gl = device.adapter_info().backend == wgpu::Backend::Gl;
    assert_eq!((passes.passes_made(), passes.walk[0].1.sheets.get().is_some()), (6 + usize::from(gl), gl));
    passes.make_sheets();
    assert_eq!((passes.passes_made(), passes.walk[0].1.sheets.get().is_some()), (7, true));
}

#[test]
fn the_clear_walls_pass_follows_the_march() {
    use crate::shapes::Cross;
    let _gpu = crate::gpu_test_lock();
    let Some((device, queue)) = test_gpu() else {
        return;
    };
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink/assembly.ink");
    let o = crate::ink_open::open(&path, &crate::ink_open::Options { seconds: 0.0, boxes: 0, grid: 100.0, fit: false, ..Default::default() }).unwrap();
    let (s, tables, _) = o.scene().unwrap();
    assert!(tables.clear_instances > 0 && s.marched > 0, "a clear lens drawn from its formula");
    let mut passes = Passes::new_for(&device, &queue, &s, &tables, 64 * 64, false, crate::shapes::March::Sampling).unwrap();
    assert!(passes.formula_pass() && passes.sheets.is_empty(), "the sampling march's clear walls' pass alone");
    let bins = |p: &Passes| p.formula.as_ref().unwrap().marches.iter().map(|m| m.bin.as_ref().map_or(0, |b| b.len())).sum::<usize>();
    let (at_open, bins_at_open) = (passes.passes_made(), bins(&passes));
    assert!(!passes.set_march(&device, crate::shapes::March::Proving), "made off the caller's thread");
    let p = passes.poll(&device, true).expect("made");
    assert!(p.switched && passes.march() == Some(crate::shapes::March::Proving), "{p:?}");
    let marches: Vec<Cross> = passes.sheets.iter().map(|(c, _)| *c).collect();
    assert!(marches.contains(&Cross::Quick) && marches.contains(&Cross::Proof), "{marches:?}");
    assert_eq!(passes.passes_made(), at_open + passes.shaders_of(Cross::Quick) + passes.shaders_of(Cross::Proof) + 2 + bins(&passes) - bins_at_open);
    for (first, want) in [(true, Cross::Quick), (false, Cross::Proof)] {
        passes.first_round(first);
        let mine = &passes.sheets.iter().find(|(c, _)| *c == want).unwrap().1;
        assert!(std::ptr::eq(passes.pick(1), mine), "round first {first}: not the {want:?} march's clear walls");
    }
    assert!(passes.set_march(&device, crate::shapes::March::Sampling));
    passes.first_round(true);
    assert!(std::ptr::eq(passes.pick(1), passes.walk[0].1.sheets.get().unwrap()));
}

#[test]
fn unsure_totals_come_from_final_groups() {
    let groups = [0x0001_0001u32, 0x0001_0000, 0];
    let bytes: Vec<_> = groups.into_iter().flat_map(u32::to_le_bytes).collect();
    assert_eq!(sum_unsure_groups(&bytes), [1, 2]);
}

struct Scripted(RefCell<VecDeque<Result<u32, TryRecvError>>>);
impl Inbox<u32> for Scripted {
    fn look(&self) -> Result<u32, TryRecvError> {
        self.0.borrow_mut().pop_front().unwrap_or(Err(TryRecvError::Disconnected))
    }
    fn wait(&self) -> Result<u32, RecvError> {
        loop {
            match self.look() {
                Ok(v) => return Ok(v),
                Err(TryRecvError::Disconnected) => return Err(RecvError),
                Err(TryRecvError::Empty) => {}
            }
        }
    }
}

#[test]
fn a_finished_making_is_never_dropped() {
    let rx = Scripted(RefCell::new(VecDeque::from([Err(TryRecvError::Empty), Ok(7), Err(TryRecvError::Disconnected)])));
    let mut seen = Vec::new();
    loop {
        match receive(&rx, false) {
            Received::Gone => break,
            r => seen.push(r),
        }
    }
    assert_eq!(seen, vec![Received::NotYet, Received::Got(7)], "the shaders sent between two looks were lost");
    let (tx, rx) = std::sync::mpsc::channel();
    assert_eq!(receive(&rx, false), Received::NotYet);
    std::thread::spawn(move || tx.send(9u32).unwrap()).join().unwrap();
    assert_eq!(receive(&rx, false), Received::Got(9));
    assert_eq!(receive(&rx, false), Received::Gone);
    let (tx, rx) = std::sync::mpsc::channel::<u32>();
    drop(tx);
    assert_eq!(receive(&rx, true), Received::Gone);
}

/// The bindings entry point `entry` of WGSL `text` reads or writes (a pipeline's `auto` layout).
fn bindings_of(text: &str, entry: &str) -> std::collections::BTreeSet<u32> {
    let module = naga::front::wgsl::parse_str(text).unwrap();
    let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(&module).unwrap();
    let k = module.entry_points.iter().position(|e| e.name == entry).unwrap_or_else(|| panic!("no entry point {entry}"));
    let ep = info.get_entry_point(k);
    module.global_variables.iter().filter(|(h, _)| !ep[*h].is_empty()).filter_map(|(_, g)| g.binding.as_ref().map(|b| b.binding)).collect()
}

/// The bytes of a group's memory entry point `entry` of WGSL `text` reaches.
fn workgroup_bytes(text: &str, entry: &str) -> u32 {
    let module = naga::front::wgsl::parse_str(text).unwrap();
    let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(&module).unwrap();
    let ep = info.get_entry_point(module.entry_points.iter().position(|e| e.name == entry).unwrap_or_else(|| panic!("no entry point {entry}")));
    let mut layouter = naga::proc::Layouter::default();
    layouter.update(module.to_ctx()).unwrap();
    module.global_variables.iter().filter(|(h, g)| !ep[*h].is_empty() && g.space == naga::AddressSpace::WorkGroup).map(|(_, g)| layouter[g.ty].size).sum()
}

#[test]
fn native_scalar_passes_use_one_register_column_per_lane() {
    use crate::{frame, interp, shapes::Cross};

    let program = interp::Text::default();
    let full = interp::wgsl(program);
    let half = interp::wgsl_for(program, frame::PIXEL_LANES);
    assert_ne!(full, half);
    assert!(interp::is_wgsl(half));
    let build = frame::Build::default();
    assert_eq!(frame::ao_passes(build, true, None, true).len(), 1);
    assert_eq!(frame::ao_passes(build, true, Some(half), false).len(), 1);
    let mixed = frame::ao_passes(build, true, Some(half), true);
    assert_eq!(mixed.len(), 2);
    assert_eq!(bindings_of(&mixed[0], "ao"), bindings_of(&mixed[1], "ao"));
    assert!(workgroup_bytes(&mixed[0], "ao") < workgroup_bytes(&mixed[1], "ao"));
    for (name, own) in [("ao", frame::ao_text_for(false)), ("shade", frame::shade_text(true, false))] {
        let text = frame::lit_pixels(frame::Build::default(), &own, Some(half), Cross::Sampling);
        let module = naga::front::wgsl::parse_str(&text).unwrap();
        let entry = module.entry_points.iter().find(|e| e.name == name).unwrap();
        assert_eq!(entry.workgroup_size, [8, 4, 1]);
        let registers = frame::PIXEL_LANES * interp::REGS as u32 * 4;
        assert!((registers..=8192).contains(&workgroup_bytes(&text, name)));
    }
}

#[test]
fn every_shader_pass_stays_within_8_storage_buffers_per_stage() {
    use crate::compiled::{Changing, Step};
    use crate::frame::{
        Build, SheetsOf, Switches, compiled_for, first_hit, lit_changing_for_hi, lit_changing_with, lit_formula_march_hi, lit_moving_hi, lit_moving_with, lit_parked_hi,
        lit_parked_with, lit_passes_hi, lit_sheets, shade_text,
    };
    use crate::interp::Text;
    use crate::shapes::{Cross, Moving, MovingPart};

    let eye = crate::frame::eye_text();
    let mut max_storage = 0u32;
    // (Each entry point's storage buffers, by its name.)
    let mut by_entry = std::collections::HashMap::<String, u32>::new();
    let mut check = |label: &str, text: &str| -> u32 {
        let mut most = 0;
        let module = naga::front::wgsl::parse_str(text).unwrap_or_else(|e| panic!("{label}: {}", e.emit_to_string(text)));
        let info =
            naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(&module).unwrap_or_else(|e| panic!("{label}: {e:?}"));
        for (k, entry) in module.entry_points.iter().enumerate() {
            let ep = info.get_entry_point(k);
            let storage = module.global_variables.iter().filter(|(h, _)| !ep[*h].is_empty()).filter(|(_, g)| matches!(g.space, naga::AddressSpace::Storage { .. })).count() as u32;
            assert!(storage <= 8, "{label}::{}: uses {storage} storage buffers (> WebGPU baseline limit of 8)", entry.name);
            max_storage = max_storage.max(storage);
            most = most.max(storage);
            let seen = by_entry.entry(format!("{label}::{}", entry.name)).or_default();
            *seen = (*seen).max(storage);
        }
        naga::back::spv::write_vec(&module, &info, &Default::default(), None).unwrap_or_else(|e| panic!("{label} SPIR-V: {e}"));
        // (MSL 2, the least wgpu's Metal backend targets: a vertex stage's instance index wants it.)
        let msl = naga::back::msl::Options { lang_version: (2, 0), ..Default::default() };
        naga::back::msl::write_string(&module, &info, &msl, &Default::default()).unwrap_or_else(|e| panic!("{label} MSL: {e}"));
        let mut hlsl = String::new();
        let (opts, pipe) = (naga::back::hlsl::Options::default(), naga::back::hlsl::PipelineOptions::default());
        naga::back::hlsl::Writer::new(&mut hlsl, &opts, &pipe).write(&module, &info, None).unwrap_or_else(|e| panic!("{label} HLSL: {e}"));
        most
    };
    // (The browser's own display passes, which no Rust pass shares: its TSR composite and the
    // blit to the canvas, RCAS-sharpened, web/src/display.ts.)
    check("web display", include_str!("../../web/src/display.wgsl"));
    check("web blit", include_str!("../../web/src/blit.wgsl"));

    let f = Changing::new(vec![Step { op: 1, a: 0, b: 0, c: 0, v: 0.0 }]);
    let part = MovingPart {
        body: 0,
        bodies: vec![0],
        formula: f.clone(),
        name: "p".into(),
        paint: Some(crate::paint::Paint { f, roots: [0, -1, -1, -1, -1, -1], cells: None }),
        own: vec![],
        first: 0,
    };
    let moving = Moving { t0: 0.0, t1: 1.0, parts: vec![part], grids: Default::default(), boxed: vec![] };
    let compiled_wgsl = moving.wgsl();
    for geo_hi in [false, true] {
        let scalar = crate::interp::wgsl_for(Text::default(), crate::frame::PIXEL_LANES);
        for text in crate::frame::ao_passes(Build::new(false, geo_hi), true, Some(scalar), true) {
            check("mixed scene AO", &text);
        }
        for (name, text) in lit_passes_hi(false, geo_hi).into_iter().chain(lit_passes_hi(true, geo_hi)) {
            check(&format!("lit:{name}:hi={geo_hi}"), &text);
        }
        for ao in [false, true] {
            let web_shade_own = crate::frame::cut(&shade_text(ao, ao), &["//I:", "//W:", "//G:"]);
            let painted = lit_changing_for_hi(false, geo_hi, &web_shade_own, Some(&compiled_wgsl), Cross::Sampling);
            check(&format!("web_shade_ao_{ao}:hi={geo_hi}"), &painted);
            check(&format!("web_shade_unpainted_ao_{ao}:hi={geo_hi}"), &lit_changing_for_hi(false, geo_hi, &web_shade_own, None, Cross::Sampling));
            // A painted scene's shade, which leaves its painted pixels (`//Y:`), and theirs
            // (`shade_paint`): the bindings web/src/shader_plan.ts gives each (a grain's `insts`: 2;
            // the paint's geometry: 4, and 5 past bank 0; `shade_paint` reads no `todo`, 41).
            let leaves = lit_changing_for_hi(false, geo_hi, &crate::frame::cut(&shade_text(ao, ao), &["//I:", "//W:", "//G:", "//Y:"]), None, Cross::Sampling);
            check(&format!("web_shade_leaves_paint_ao_{ao}:hi={geo_hi}"), &leaves);
            let grain: &[u32] = if ao { &[2] } else { &[] };
            assert_eq!(bindings_of(&leaves, "shade"), [&[0, 1, 7, 20, 21, 25, 26, 28, 29, 30, 33, 40, 41, 42][..], grain].concat().into_iter().collect());
            let geo: &[u32] = if geo_hi { &[2, 4, 5] } else { &[2, 4] };
            assert_eq!(bindings_of(&painted, "shade_paint"), [&[0, 1, 7, 20, 21, 25, 26, 28, 29, 30, 33, 40, 42][..], geo].concat().into_iter().collect());
            // As a browser draws them, unbounded: `shade_paint` with the interpreter's paints
            // in groups of 32 (web/src/shaders.ts `buildShadePaintInterpWgsl`), private
            // registers (so `fw` is dropped and group memory is only the 16 B group state);
            // the shade with 8 bytes for its painted.
            let web = |t: &str| t.replacen("const BOUNDED: bool = true;", "const BOUNDED: bool = false;", 1);
            let lanes = crate::interp::wgsl(Text { paint_regs: crate::interp::REGS as u32, ..Text::default() }.shade_paint());
            let interp_painted = web(&lit_changing_for_hi(false, geo_hi, &web_shade_own, Some(lanes.as_str()), Cross::Sampling));
            check(&format!("web_shade_paint_interp_ao_{ao}:hi={geo_hi}"), &interp_painted);
            assert_eq!(bindings_of(&interp_painted, "shade_paint"), bindings_of(&painted, "shade_paint"));
            assert_eq!(workgroup_bytes(&interp_painted, "shade_paint"), 16);
            let leaves = web(&leaves);
            check(&format!("web_shade_leaves_paint_unbounded_ao_{ao}:hi={geo_hi}"), &leaves);
            assert_eq!(workgroup_bytes(&leaves, "shade"), 16 + 8);
        }
        // (The floor's map's rays, never out of work, and of no pixels: no `todo`, no `gbuf`.)
        let cast = crate::frame::ground_text(Build::new(false, geo_hi));
        check(&format!("ground:hi={geo_hi}"), &cast);
        assert_eq!(bindings_of(&cast, "ground_cast"), geo_bindings(GROUND_CAST_B.to_vec(), geo_hi).into_iter().collect());
        for (name, own) in [("eye", eye.as_str()), ("lamp", include_str!("lamp.wgsl")), ("between", "")] {
            check(&format!("parked:{name}:hi={geo_hi}"), &lit_parked_hi(false, geo_hi, own));
        }
        for march in [Cross::Quick, Cross::Proof, Cross::Sampling] {
            for (name, own) in [
                ("eye", eye.as_str()),
                ("sheets", include_str!("sheets.wgsl")),
                ("lamp", include_str!("lamp.wgsl")),
                ("shade", include_str!("shade.wgsl")),
                ("ao", include_str!("ao.wgsl")),
            ] {
                check(&format!("compiled:{name}:{march:?}:hi={geo_hi}"), &lit_changing_for_hi(false, geo_hi, own, Some(&compiled_wgsl), march));
            }
            check(&format!("compiled:moving sheets:{march:?}:hi={geo_hi}"), &lit_moving_hi(false, geo_hi, include_str!("sheets.wgsl"), Some(&compiled_wgsl), march));
            // (The clear walls with a clear part's paint alone, and with every formula marched: at rest and moving.)
            for (moving, marches) in [(false, false), (false, true), (true, false), (true, true)] {
                let b = Build::new(false, geo_hi);
                check(&format!("sheets:moving={moving}:marches={marches}:{march:?}:hi={geo_hi}"), &lit_sheets(b, moving, Some(&compiled_wgsl), march, marches, SheetsOf::Every));
            }
            for stage in [0, 1] {
                check(&format!("fmarch:{march:?}:s{stage}:hi={geo_hi}"), &lit_formula_march_hi(false, geo_hi, &compiled_wgsl, march, stage));
            }
        }
        for wide in [Text::default(), Text { wide: true, slots: 64, slope_slots: 64, paint_wide: true, ..Text::default() }] {
            let interp = crate::interp::wgsl(wide);
            for (name, own) in [
                ("eye", eye.as_str()),
                ("sheets", include_str!("sheets.wgsl")),
                ("lamp", include_str!("lamp.wgsl")),
                ("shade", include_str!("shade.wgsl")),
                ("ao", include_str!("ao.wgsl")),
            ] {
                check(&format!("interp:{name}:{wide:?}:hi={geo_hi}"), &lit_changing_for_hi(false, geo_hi, own, Some(interp), Cross::Sampling));
            }
            for (name, own) in [("sheets", include_str!("sheets.wgsl")), ("ao", include_str!("ao.wgsl"))] {
                check(&format!("interp:moving {name}:{wide:?}:hi={geo_hi}"), &lit_moving_hi(false, geo_hi, own, Some(interp), Cross::Sampling));
            }
            for moving in [false, true] {
                check(
                    &format!("interp:sheets left:moving={moving}:{wide:?}:hi={geo_hi}"),
                    &lit_sheets(Build::new(false, geo_hi), moving, Some(interp), Cross::Sampling, true, SheetsOf::Left),
                );
            }
            check(&format!("interp:fmarch:{wide:?}:hi={geo_hi}"), &lit_formula_march_hi(false, geo_hi, interp, Cross::Sampling, 0));
        }
        for stats in [false, true] {
            check(&format!("first_hit:stats={stats}:hi={geo_hi}"), &first_hit(&Switches { stats, entry: true, geo_hi, ..Default::default() }));
        }
        // (Every pass's rays in pairs and in singles, its DAGs in memory and in registers.)
        for (fused, ops_reg64, fast_f32) in (0..8).map(|k| (k & 1 != 0, k & 2 != 0, k & 4 != 0)) {
            let b = Build { fused, geo_hi, ops_reg64, fast_f32 };
            let at = format!("fused={fused}:reg64={ops_reg64}:fast={fast_f32}:hi={geo_hi}");
            check(&format!("eye:{at}"), &lit_changing_with(b, &eye, None, Cross::Proof));
            check(&format!("compiled sheets:{at}"), &lit_changing_with(b, include_str!("sheets.wgsl"), Some(&compiled_wgsl), Cross::Sampling));
            check(&format!("parked lamp:{at}"), &lit_parked_with(b, include_str!("lamp.wgsl")));
            check(&format!("moving ao:{at}"), &lit_moving_with(b, include_str!("ao.wgsl"), None, Cross::Proof));
            check(&format!("first_hit:{at}"), &first_hit(&Switches { stats: true, entry: true, fused, geo_hi, ops_reg64, fast_f32, ..Default::default() }));
        }
        for moving in [false, true] {
            check(&format!("sheets:moving={moving}:hi={geo_hi}"), &lit_sheets(Build::new(true, geo_hi), moving, None, Cross::Proof, false, SheetsOf::Every));
            check(&format!("sheets as fitted:moving={moving}:hi={geo_hi}"), &lit_sheets(Build::new(true, geo_hi), moving, None, Cross::Sampling, false, SheetsOf::Fitted));
        }
        let s = Switches { entry: true, changing: true, geo_hi, ..Default::default() };
        check(
            &format!("first_hit:changing:hi={geo_hi}"),
            &(first_hit(&s) + "const K_GROUP: u32 = 1u;\nconst K_LAST: bool = true;\n" + &compiled_for(&compiled_wgsl, Cross::Sampling)),
        );
    }
    check("web ao filter", include_str!("../../web/src/ao_filter.wgsl"));
    assert_eq!(check("instance eye update", include_str!("eye_update.wgsl")), 2);
    check("the guesses from the picture before", include_str!("reproj_seed.wgsl"));
    check("web guesses", &crate::frame::cut(include_str!("reproj_seed.wgsl"), &["//W:"]));
    // The window's composites, with the rigid motion of each body: image, seen, kept,
    // selected, veil, motion; the browser's compute pass writes no storage from a fragment.
    assert_eq!(check("the window picture", include_str!("../viewer/show.wgsl")), 6);
    assert_eq!(check("the browser's composite", include_str!("../../web/src/display.wgsl")), 5);
    assert!(max_storage <= 8, "max storage buffers per stage = {max_storage}");
    // The clear walls over a set of rows: the tiles' plan reads `left` and writes the dispatch;
    // a tile's group reads tables, instances, geometry and what each pixel sees, writes the veil,
    // and reads its tile from `left` (no `todo`); the eye lists the tiles in the `left` it had.
    let of = |label: &str| *by_entry.get(label).unwrap_or_else(|| panic!("{label}: not checked"));
    assert_eq!(of("lit:plan sheets:hi=false::plan_sheets"), 2);
    assert_eq!(of("lit:plan sheets:hi=false::plan_paint"), 2);
    assert_eq!(bindings_of(crate::frame::PLAN_SHEETS, "plan_paint"), [42, 54].into());
    for moving in [false, true] {
        assert_eq!(of(&format!("sheets:moving={moving}:hi=false::sheets_tiled")), 6);
        assert_eq!(of(&format!("sheets:moving={moving}:marches=true:Sampling:hi=false::sheets_tiled")), 6);
        assert_eq!(of(&format!("sheets:moving={moving}:hi=false::sheets")), 7);
    }
    assert_eq!(of("lit:eye:hi=false::eye"), 6);
    assert_eq!(of("parked:eye:hi=false::eye"), 8);
}

#[test]
fn geometry_reads_stay_exact_across_chunk_boundaries() {
    use crate::frame::{self, GEO_BANK0_MAX_WORDS, GEO_TEX_LAYER_WORDS, GEO_TEX_WIDTH};
    const CAP: u32 = 16_777_216;
    use crate::lit::shots;

    // 1. Verify split calculation never exceeds 64 MiB Bank 0 or device binding cap, even at 512 MiB+!
    let words_512mib = (512usize << 20) / 4;
    let split_128 = frame::geo_split_words(words_512mib, 128 << 20, CAP);
    assert_eq!(split_128, CAP);
    assert!(split_128 as u64 * 4 <= 64 << 20);
    let split_32 = frame::geo_split_words(words_512mib, 32 << 20, CAP);
    assert_eq!(split_32 as u64 * 4, 32 << 20);
    // A device that binds it all has no second bank.
    assert_eq!(frame::geo_split_words(words_512mib, 2 << 30, GEO_BANK0_MAX_WORDS) as usize, words_512mib);
    // Verify >128 MiB virtual word offset maps cleanly within texture array bounds.
    let virt_200mib_word: u32 = (200u32 << 20) / 4;
    let hi = virt_200mib_word - split_128;
    let texel = hi >> 2;
    let x = texel & (GEO_TEX_WIDTH - 1);
    let y = (texel >> 10) & 1023;
    let layer = texel >> 20;
    assert_eq!(layer, (200 - 64) / 16); // layer 8 in 16 MiB/layer overflow
    assert!(x < GEO_TEX_WIDTH && y < 1024 && layer < 256);
    assert_eq!(split_128 + (((layer << 20) | (y << 10) | x) << 2) + (hi & 3), virt_200mib_word);

    let _gpu = crate::gpu_test_lock();
    let Some((device, queue)) = test_gpu() else {
        return;
    };

    // 2. Direct GPU probe across prg -> geo_hi boundary for BOTH single-layer (<=16 MiB)
    //    and multi-layer (>16 MiB) overflow textures (GLES requires a true 2D array target even
    //    when overflow fits in one layer).
    let small_split = 16u32;
    let text = frame::first_hit(&frame::Switches { geo_hi: true, ..Default::default() })
        + "\n@group(0) @binding(60) var<storage, read> probe_idx: array<u32>;\n\
           @group(0) @binding(61) var<storage, read_write> probe_out: array<u32>;\n\
           @compute @workgroup_size(1) fn probe(@builtin(global_invocation_id) id: vec3u) {\n\
             probe_out[id.x] = geo_word(probe_idx[id.x]);\n\
           }\n";
    let pipe = frame::pipeline(&device, "probe", &text, true, None, false);
    let lay = frame::Meta { geo_split: small_split, ..Default::default() };
    let lay_buf = crate::readback::upload(&device, &queue, "probe-lay", bytemuck::bytes_of(&lay), wgpu::BufferUsages::UNIFORM);
    let run_probe = |total_words: usize, probe_indices: &[u32]| {
        let mut all_words = vec![0u32; total_words];
        for (i, &idx) in probe_indices.iter().enumerate() {
            all_words[idx as usize] = 0xa500_0000u32 ^ ((i as u32 + 1) * 0x0101_0101);
        }
        let bank0 = crate::readback::upload(&device, &queue, "probe-bank0", bytemuck::cast_slice(&all_words[..small_split as usize]), wgpu::BufferUsages::STORAGE);
        let (_tex, view, _) = upload_geo_hi(&device, &queue, &all_words[small_split as usize..]).unwrap();
        let idx_buf = crate::readback::upload(&device, &queue, "probe-idx", bytemuck::cast_slice(probe_indices), wgpu::BufferUsages::STORAGE);
        let out_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("probe-out"),
            size: (probe_indices.len() * 4) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipe.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry { binding: 4, resource: bank0.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(&view) },
                wgpu::BindGroupEntry { binding: 7, resource: lay_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 60, resource: idx_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 61, resource: out_buf.as_entire_binding() },
            ],
        });
        let mut enc = device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipe);
            pass.set_bind_group(0, &bg, &[]);
            pass.dispatch_workgroups(probe_indices.len() as u32, 1, 1);
        }
        queue.submit([enc.finish()]);
        let got_bytes = crate::readback::read(&device, &queue, &out_buf, 0, out_buf.size());
        let got: &[u32] = bytemuck::cast_slice(&got_bytes);
        for (i, &idx) in probe_indices.iter().enumerate() {
            assert_eq!(got[i], all_words[idx as usize], "mismatch at virtual word {idx} (total_words={total_words})");
        }
    };
    run_probe((small_split + 4 * 1024 + 32) as usize, &[0, 1, 15, 16, 17, 18, 19, 16 + 4 * 1024, 16 + 4 * 1024 + 31]);
    run_probe(
        (small_split + GEO_TEX_LAYER_WORDS + 1024) as usize,
        &[
            0,
            1,
            15,
            16, // first word of geo_hi layer 0
            17,
            18,
            19,
            16 + 4 * 1024,                // row 1 of layer 0
            16 + GEO_TEX_LAYER_WORDS - 1, // last word of layer 0
            16 + GEO_TEX_LAYER_WORDS,     // first word of layer 1
            16 + GEO_TEX_LAYER_WORDS + 777,
        ],
    );

    // 3. End-to-end render equivalence: force Bank 0 = 16 words so meta, tree, surf, moment, and interp
    //    all span the chunk boundary, and verify bit-exact RGBA equality with single-bank rendering!
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink/assembly.ink");
    let o =
        crate::ink_open::open(&path, &crate::ink_open::Options { seconds: 0.0, boxes: 0, grid: 40.0, fit: true, fit_in_background: false, fit_seconds: 0.0, ..Default::default() })
            .unwrap();
    let (mut s, tables, _) = o.scene().unwrap();
    let (w, h) = (64u32, 64u32);
    let centre: [f64; 3] = std::array::from_fn(|k| 0.5 * (s.lo[k] as f64 + s.hi[k] as f64));
    let span: f64 = (0..3).map(|k| (s.hi[k] as f64 - s.lo[k] as f64).powi(2)).sum::<f64>().sqrt().max(1.0);
    let eye = [centre[0] + span, centre[1] - span, centre[2] + 0.7 * span];
    let mut fwd: [f64; 3] = std::array::from_fn(|k| centre[k] - eye[k]);
    let fl = (fwd[0] * fwd[0] + fwd[1] * fwd[1] + fwd[2] * fwd[2]).sqrt();
    fwd = fwd.map(|v| v / fl);
    let mut right = [fwd[1], -fwd[0], 0.0];
    let rl = (right[0] * right[0] + right[1] * right[1]).sqrt();
    right = right.map(|v| v / rl);
    let up = [right[1] * fwd[2] - right[2] * fwd[1], right[2] * fwd[0] - right[0] * fwd[2], right[0] * fwd[1] - right[1] * fwd[0]];
    let cam = shots::Cam {
        eye: [eye[0] as f32, eye[1] as f32, eye[2] as f32, 0.0],
        right: [right[0] as f32, right[1] as f32, right[2] as f32, 0.0],
        up: [up[0] as f32, up[1] as f32, up[2] as f32, 0.0],
        fwd: [fwd[0] as f32, fwd[1] as f32, fwd[2] as f32, 0.0],
        scale: 0.5,
        aspect: 1.0,
        width: w,
        height: h,
    };
    let shot = shots::Shot { flags: shots::LOOKS | shots::SHADOW | shots::GROUND | shots::CLEAR, ..Default::default() };
    let light = shots::light(&shot, s.lo, s.hi, 35.0, w, tables.roots);
    let render = |cap_words: u32, scene: &mut crate::scene::Scene| -> Vec<u8> {
        let p = Passes::new_with_geo_cap(&device, &queue, scene, &tables, (w * h) as u64, 0, false, crate::shapes::March::Sampling, true, cap_words).unwrap();
        p.set(&queue, scene, eye, &cam, &light);
        let mut enc = device.create_command_encoder(&Default::default());
        p.encode(&mut enc, w, h, &light, true, &mut |_, _, _| None);
        queue.submit([enc.finish()]);
        crate::readback::read(&device, &queue, &p.image, 0, (w * h * 4) as u64)
    };
    let img_whole = render(GEO_BANK0_MAX_WORDS, &mut s);
    let img_split = render(16, &mut s);
    assert_eq!(img_whole, img_split, "chunked rendering with 16-word Bank 0 must be bit-identical to unchunked");
}

/// The most formula rounds any picture of the last half second took, and one to spare; all of them after one cut short, which
/// a lamp's says by its count alone.
#[test]
fn a_moving_picture_runs_the_rounds_the_last_ones_took() {
    let settled = |used: [u32; 2]| (0..ROUNDS_SEEN).fold(RoundsUsed::ALL, |r, _| r.after(used));
    let r = settled([2, 0]);
    assert_eq!(r.most, [3, 1]);
    assert_eq!((r.after([3, 1]).most, r.after([3, 1]).after([1, 0]).most), ([4, 2], [4, 2]));
    // (One more than it ran: rays still on their way.)
    assert!(r.short([4, 0]) && r.short([2, 2]) && !r.short([3, 1]) && !RoundsUsed::ALL.short([9, 9]));
    assert_eq!(r.after([2, 2]), RoundsUsed::ALL);
    assert_eq!(RoundsUsed::ALL.after([2, 0]).most, [MOVING_ROUNDS; 2]);
    assert_eq!(settled([9, 8]).most, [MOVING_ROUNDS; 2]);
}

#[test]
fn moving_lamp_parked_and_inside_belt_invariants_hold() {
    assert_eq!(MOVING_ROUNDS, 8);
    let lamp = crate::frame::lit_moving_parked_with(crate::frame::Build::new(false, false), &crate::frame::lamp_fast_text());
    assert!(lamp.contains("fn lamp_half("));
    assert!(lamp.contains("const FAST_F32: bool = true;"));
    assert!(lamp.contains("park_begin(false, false);"));
    assert!(lamp.contains("fjob_set_quad(fslot, need);"));
    assert!(lamp.contains("park(max(kept, 0.0), F_LAMP);"));

    let eye = crate::frame::lit_parked(false, &crate::frame::eye_text());
    assert!(eye.contains("(!EYE_RAY || came_in > 0.0)"));
    assert!(eye.contains(&format!("const F_KMOST: u32 = {}u;", super::buffers::BOXES_PER_SLOT)));
}
