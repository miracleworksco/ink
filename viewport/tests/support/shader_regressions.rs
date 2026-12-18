use super::{host_gpu, one_at_a_time};
use bytemuck::{Pod, Zeroable, cast_slice};
use ink_viewport::Gpu;
use ink_viewport::frame::{self, FLay, FormulaJob, Meta, Round, Seen};
use ink_viewport::lit::shots::{Cam, Lit};
use ink_viewport::scene::{GpuInst, TNode};
use wgpu::util::DeviceExt;

fn buffer(gpu: &Gpu, data: &[impl Pod], usage: wgpu::BufferUsages) -> wgpu::Buffer {
    gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: cast_slice(data), usage })
}

fn storage(gpu: &Gpu, data: &[impl Pod]) -> wgpu::Buffer {
    buffer(gpu, data, wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST)
}

fn uniform(gpu: &Gpu, data: impl Pod) -> wgpu::Buffer {
    buffer(gpu, &[data], wgpu::BufferUsages::UNIFORM)
}

fn compute(gpu: &Gpu, text: &str, entries: &[&str], bindings: &[(u32, wgpu::Buffer)]) {
    let module = naga::front::wgsl::parse_str(text).unwrap_or_else(|e| panic!("{}", e.emit_to_string(text)));
    let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(&module).unwrap();
    let shader = gpu.device.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(text.into()) });
    let dummy_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba32Uint,
        usage: wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let dummy_view = dummy_tex.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() });
    let mut enc = gpu.device.create_command_encoder(&Default::default());
    for &entry in entries {
        let index = module.entry_points.iter().position(|e| e.name == entry).unwrap();
        let used = info.get_entry_point(index);
        let bindings: Vec<_> = module
            .global_variables
            .iter()
            .filter(|(h, _)| !used[*h].is_empty())
            .filter_map(|(_, var)| var.binding.as_ref())
            .map(|r| {
                if r.binding == 5 && !bindings.iter().any(|(b, _)| *b == 5) {
                    wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(&dummy_view) }
                } else {
                    wgpu::BindGroupEntry { binding: r.binding, resource: bindings.iter().find(|(b, _)| *b == r.binding).unwrap().1.as_entire_binding() }
                }
            })
            .collect();
        let pipeline = gpu.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some(entry),
            layout: None,
            module: &shader,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            cache: None,
        });
        let group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &pipeline.get_bind_group_layout(0), entries: &bindings });
        let mut pass = enc.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(1, 1, 1);
    }
    gpu.queue.submit([enc.finish()]);
}

fn camera() -> Cam {
    Cam { eye: [0.0, 0.0, 1.0, 0.0], fwd: [0.0, 0.0, -1.0, 0.0], right: [1.0, 0.0, 0.0, 0.0], up: [0.0, 1.0, 0.0, 0.0], width: 1, height: 1, scale: 1.0, aspect: 1.0 }
}

fn instance() -> GpuInst {
    GpuInst { m: [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]], unit: [1.0; 4], ..GpuInst::zeroed() }
}

fn fpack(gpu: &Gpu, jobs: &[FormulaJob], list: &[u32], boxes: &[[u32; 8]]) -> (wgpu::Buffer, wgpu::Buffer) {
    let job_w: &[u32] = cast_slice(jobs);
    let box_w: &[u32] = cast_slice(boxes);
    let flay = FLay {
        cap: jobs.len().max(1) as u32,
        carry_cap: 2,
        box_cap: boxes.len().max(1) as u32,
        job_at: 0,
        list_at: job_w.len() as u32,
        carry_at: (job_w.len() + list.len()) as u32,
        box_at: (job_w.len() + list.len() + 32) as u32,
        bin_at: (job_w.len() + list.len() + 32 + box_w.len()) as u32,
    };
    let mut mem = Vec::with_capacity(flay.bin_at as usize + boxes.len().max(1));
    mem.extend_from_slice(job_w);
    mem.extend_from_slice(list);
    mem.resize(flay.box_at as usize, 0);
    mem.extend_from_slice(box_w);
    mem.resize(flay.bin_at as usize + boxes.len().max(1), 0);
    (uniform(gpu, flay), storage(gpu, &mem))
}

/// fatom's answers (lit/formula_walk.wgsl `F_RES_AT`), past fctl and the binned march's groups.
const RES_AT: usize = frame::FORMULA_CTL_BYTES as usize / 4;

fn fatom_buf(gpu: &Gpu, ctl: &[u32], answers: &[[u32; 4]]) -> wgpu::Buffer {
    let mut words = vec![0u32; RES_AT];
    let n = ctl.len().min(RES_AT);
    words[..n].copy_from_slice(&ctl[..n]);
    words.extend_from_slice(cast_slice(answers));
    storage(gpu, &words)
}

#[test]
fn overlapping_formula_boxes_keep_the_winners_normal_when_the_ray_resumes() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else { return };
    let job = FormulaJob { q: 3.0, best: 1e30, unsure: 1e30, near: 1e30, band: 1e30, packed: FormulaJob::pack(0, 2, 0), ..Default::default() };
    let boxes = [[0, 0, 0, 5.0f32.to_bits(), 1.0f32.to_bits(), 0, 3, 0], [0, 0, 0, 5.0f32.to_bits(), 2.0f32.to_bits(), 0, 7, 0]];
    let r = f32::MAX.to_bits();
    let answers = [[3.0f32.to_bits(), r, 0, r], [r, r, 0, r]];
    let text = ink_viewport::shapes::none().replace("return vec4f(1.0, 0.0, 0.0, 0.0);", "return select(vec4f(1.0, 0.0, 1.0, 0.0), vec4f(1.0, 1.0, 0.0, 0.0), k == 1u);");
    let text = frame::lit_formula_march(false, &text, ink_viewport::shapes::Cross::Sampling, 0);
    let mut prg = [0u32; 32];
    prg[3 + 1] = 1;
    prg[7 + 1] = 2;
    let mut lit = Lit::zeroed();
    lit.clear = u32::MAX;
    let round = Round { head: [0, 1, 0, u32::MAX], ..Default::default() };
    let gbuf = storage(&gpu, &[Seen::default()]);
    let (flay, fmem) = fpack(&gpu, &[job], &[0u32; 3], &boxes);
    let mut ctl = [0u32; 16];
    ctl[3] = 1;
    let fatom = fatom_buf(&gpu, &ctl, &answers);
    let lay = Meta { prg_len: prg.len() as u32, ..Default::default() };
    compute(
        &gpu,
        &text,
        &["fsettle", "fnormal"],
        &[
            (0, uniform(&gpu, camera())),
            (1, storage(&gpu, &[0u32; 4])),
            (2, storage(&gpu, &[instance()])),
            (4, storage(&gpu, &prg)),
            (7, uniform(&gpu, lay)),
            (20, uniform(&gpu, lit)),
            (21, gbuf.clone()),
            (40, uniform(&gpu, round)),
            (41, storage(&gpu, &[0u32])),
            (42, storage(&gpu, &[0u32; 81])),
            (49, flay),
            (50, fmem.clone()),
            (52, fatom.clone()),
        ],
    );
    let hit: Seen = bytemuck::pod_read_unaligned(&gpu.read(&gbuf, 0, gbuf.size()));
    let saved: FormulaJob = bytemuck::pod_read_unaligned(&gpu.read(&fmem, 0, size_of::<FormulaJob>() as u64));
    assert_eq!((hit.t, hit.inst, hit.n), (4.0, 0, [1.0, 0.0, 0.0]), "{hit:?}");
    assert_eq!((saved.drec, saved.dtin, saved.flags()), (7, 2.0, 1));
    assert_eq!(gpu.read(&fatom, 8, 4), 1u32.to_le_bytes(), "the ray is on the next walk's list");
}

#[test]
fn formula_marches_distinguish_a_cut_witness_from_a_crossing_and_respect_the_lamps_end() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else { return };
    use ink_viewport::shapes::Cross;
    let code = ink_viewport::shapes::none()
        .replacen("return 1.0;", "return select(p.z, -0.5, k == 1u);", 1)
        .replacen("return vec2f(1.0);", "return select(az, vec2f(-2.0, 1.0), k == 1u);", 1)
        .replacen("return vec4f(1.0, 1.0, 0.0, 0.0);", "return select(vec4f(az, dir.z, dir.z), vec4f(-2.0, 1.0, 0.0, 0.0), k == 1u);", 1);
    for march in [Cross::Sampling, Cross::Quick, Cross::Proof] {
        let text = frame::lit_formula_march(false, &code, march, 0);
        let proof = frame::lit_formula_march(false, &code, Cross::Proof, 1);
        let run = |flags, best, start: f32, rec| {
            let job = FormulaJob { q: 1e30, best, unsure: 1e30, near: 1e30, band: 1e30, packed: FormulaJob::pack(flags, 1, 0), ..Default::default() };
            let boxes = [[0, 0, start.to_bits(), 4.0f32.to_bits(), 2.0f32.to_bits(), 0, rec, 0]];
            let inf = f32::INFINITY.to_bits();
            let lit = Lit { slice: [0.0, 0.0, -1.0, -1.0], sun: [0.0, 0.0, -1.0, 0.0], ..Lit::zeroed() };
            let round = Round { head: [0, 1, 0, u32::MAX], ..Default::default() };
            let seen = storage(&gpu, &[Seen { inst: -1, sun: 2, ..Default::default() }]);
            let mut ctl = [0u32; 16];
            ctl[3] = 1;
            ctl[5] = 4;
            ctl[6] = 4;
            ctl[7] = 1;
            let (flay, fmem) = fpack(&gpu, &[job], &[0u32; 11], &boxes);
            let fatom = fatom_buf(&gpu, &ctl, &[[inf, inf, 0, inf]]);
            let prg = [512u32, 0, 0, 1.0f32.to_bits(), 512, 1, 0, 0];
            let lay = Meta { prg_len: prg.len() as u32, ..Default::default() };
            let bindings = [
                (0, uniform(&gpu, camera())),
                (1, storage(&gpu, &[0u32; 4])),
                (2, storage(&gpu, &[instance()])),
                (4, storage(&gpu, &prg)),
                (7, uniform(&gpu, lay)),
                (20, uniform(&gpu, lit)),
                (21, seen.clone()),
                (40, uniform(&gpu, round)),
                (41, storage(&gpu, &[0u32])),
                (42, storage(&gpu, &[0u32; 81])),
                (49, flay),
                (50, fmem),
                (52, fatom),
            ];
            if matches!(march, Cross::Quick) {
                compute(&gpu, &text, &["fmarch"], &bindings);
                compute(&gpu, &proof, &["fmarch", "fsettle"], &bindings);
            } else {
                compute(&gpu, &text, &["fmarch", "fsettle"], &bindings);
            }
            let hit = bytemuck::pod_read_unaligned::<Seen>(&gpu.read(&seen, 0, seen.size()));
            let shadow = hit.sun;
            (hit, shadow)
        };
        let cap = 0xc0000000u32;
        let (wall, _) = run(0, 1e30, 0.0, cap);
        assert_eq!((wall.t, wall.inst), (2.0, 0), "zero at the cavity's box face is the wall: {wall:?}");
        let (nearer, _) = run(0, 1.5, -1.0, cap);
        assert_eq!((nearer.t, nearer.inst, nearer.flags), (1.0, 0, 0), "a cap can precede the hit already known: {nearer:?}");
        let (uncertain, _) = run(0, 1.5, -1.0, cap | 4);
        assert_eq!((uncertain.t, uncertain.inst, uncertain.flags & 8 != 0), (1.0, 0, !matches!(march, Cross::Sampling)), "{uncertain:?}");
        assert_eq!(run(2, 3.0, 0.99, 0).1, 0, "a wall just before the cut casts a shadow");
        assert_eq!(run(2, 3.0, 1.01, 0).1, 1, "a wall just after the cut casts no shadow");
    }
}

#[test]
fn a_proved_formula_cap_prunes_later_boxes_at_the_cut() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else { return };
    let code = ink_viewport::shapes::none().replacen("return 1.0;", "return -1.0;", 1);
    let text = frame::lit_formula_march(false, &code, ink_viewport::shapes::Cross::Sampling, 0);
    let lit = Lit { slice: [0.0, 0.0, -1.0, -1.0], ..Lit::zeroed() };
    let round = Round { head: [0, 1, 0, u32::MAX], ..Default::default() };
    let job = FormulaJob { best: 1e30, packed: FormulaJob::pack(0, 2, 0), ..Default::default() };
    let mut ctl = [0u32; 16];
    ctl[3] = 1;
    ctl[5] = 1;
    ctl[7] = 2;
    let cap = 0xc0000000;
    let inf = f32::INFINITY.to_bits();
    let prg = [512u32, 0, 0, 1.0f32.to_bits()];
    let lay = Meta { prg_len: prg.len() as u32, ..Default::default() };
    for (tins, proved, expected) in [([9.0f32, 3.0], 0, [2, 0]), ([9.0, 3.0], 1, [2, 2])] {
        let boxes = tins.map(|tin| [0, 0, 0, 1.0f32.to_bits(), tin.to_bits(), 0, cap, 0]);
        let mut answers = [[inf, inf, 0, inf]; 2];
        answers[proved] = [0, inf, 2, inf];
        let (flay, fmem) = fpack(&gpu, &[job], &[0u32; 3], &boxes);
        let fatom = fatom_buf(&gpu, &ctl, &answers);
        compute(
            &gpu,
            &text,
            &["fmarch"],
            &[
                (0, uniform(&gpu, camera())),
                (2, storage(&gpu, &[instance()])),
                (4, storage(&gpu, &prg)),
                (7, uniform(&gpu, lay)),
                (20, uniform(&gpu, lit)),
                (40, uniform(&gpu, round)),
                (41, storage(&gpu, &[0u32])),
                (42, storage(&gpu, &[0u32; 81])),
                (49, flay),
                (50, fmem),
                (52, fatom.clone()),
            ],
        );
        let result: [[u32; 4]; 2] = bytemuck::pod_read_unaligned(&gpu.read(&fatom, 4 * RES_AT as u64, 32));
        assert_eq!(result.map(|answer| answer[2]), expected);
    }
}

/// Same rays, one box each, with spare slots reserved. Splitting formulas
/// into two shaders must not move the sample boundaries along those rays.
#[test]
fn grouping_shaders_does_not_move_ray_samples() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else { return };
    let groups = ink_viewport::shapes::formula_group_wgsl(&[vec![1], vec![2]]).unwrap();
    let text = frame::lit_formula_bin_with(frame::Build::new(false, false), &groups);
    for (parked, slots, first) in [(4096u32, 4u32, 2048u32), (16384, 4, 8192), (8192, 31, 8191), (300000, 2, 1234)] {
        let mut ctl = [0u32; RES_AT];
        ctl[3] = parked; // F_PARKED
        ctl[7] = slots; // F_K
        ctl[16..18].copy_from_slice(&[first, parked - first]);
        // Preserve the unbinned walk's thread budget even with 31 slots per ray.
        let pieces = (262144 / (parked * slots)).clamp(1, 32);
        for entry in ["fplan_march", "fplan_groups", "fplan_direct"] {
            let fatom = storage(&gpu, &ctl);
            let args = storage(&gpu, &[0u32; frame::FORMULA_ARGS_BYTES as usize / 4]);
            let layout = FLay { box_cap: parked * slots, ..FLay::zeroed() };
            compute(&gpu, &text, &[entry], &[(49, uniform(&gpu, layout)), (52, fatom.clone()), (54, args.clone())]);
            let word = |b, at| u32::from_ne_bytes(gpu.read(b, at, 4).try_into().unwrap());
            assert_eq!(word(&fatom, 4 * 5), pieces, "{entry}, {parked} rays, {slots} slots");
            if entry == "fplan_march" {
                assert_eq!(word(&args, frame::F_MARCH_ARGS), (parked * slots * pieces).div_ceil(64));
            } else {
                assert_eq!(word(&args, frame::F_GROUP_ARGS), (first * pieces).div_ceil(64));
                assert_eq!(word(&args, frame::F_GROUP_ARGS + 16), ((parked - first) * pieces).div_ceil(64));
            }
        }
    }
}

/// Setting the host piece-cap word (`fargs[F_WALK_ARGS + 3] = 1`) must hold `F_M1` at 1 across
/// every planner and band/retry queue size so adaptive banding never shifts ray sample boundaries.
#[test]
fn piece_cap_word_holds_march_subdivision_fixed() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else { return };
    let groups = ink_viewport::shapes::formula_group_wgsl(&[vec![1], vec![2]]).unwrap();
    let text = frame::lit_formula_bin_with(frame::Build::new(false, false), &groups);
    for (parked, slots, first) in [(64u32, 4u32, 32u32), (4096, 4, 2048), (8192, 31, 8191), (300000, 2, 1234)] {
        let mut ctl = [0u32; RES_AT];
        ctl[3] = parked; // F_PARKED
        ctl[7] = slots; // F_K
        ctl[16..18].copy_from_slice(&[first, parked - first]);
        for entry in ["fplan_march", "fplan_groups", "fplan_direct"] {
            let fatom = storage(&gpu, &ctl);
            let mut init_args = [0u32; frame::FORMULA_ARGS_BYTES as usize / 4];
            init_args[(frame::F_WALK_ARGS / 4) as usize + 3] = 1;
            let args = storage(&gpu, &init_args);
            let layout = FLay { box_cap: parked * slots, ..FLay::zeroed() };
            compute(&gpu, &text, &[entry], &[(49, uniform(&gpu, layout)), (52, fatom.clone()), (54, args.clone())]);
            let word = |b, at| u32::from_ne_bytes(gpu.read(b, at, 4).try_into().unwrap());
            assert_eq!(word(&fatom, 4 * 5), 1, "{entry}, {parked} rays, {slots} slots");
            if entry == "fplan_march" {
                assert_eq!(word(&args, frame::F_MARCH_ARGS), (parked * slots).div_ceil(64));
            } else {
                assert_eq!(word(&args, frame::F_GROUP_ARGS), first.div_ceil(64));
                assert_eq!(word(&args, frame::F_GROUP_ARGS + 16), (parked - first).div_ceil(64));
            }
        }
    }
}

/// A stage-0 march of several groups' shaders bins the round's boxes by group (formula_walk.wgsl
/// `fplan_bin`, `fbin_count`, `fplan_groups`, `fbin_scatter`): each group's run of fbin holds its
/// boxes alone (none past a slot's own, none of no group's formula), and its march is sized for them.
#[test]
fn a_march_of_several_groups_bins_each_groups_boxes_alone() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else { return };
    let groups = ink_viewport::shapes::formula_group_wgsl(&[vec![1], vec![2], vec![]]).unwrap();
    let text = frame::lit_formula_bin_with(frame::Build::new(false, false), &groups);
    // (Records 0, 2 and 4 name formulas 1, 2 and 3: geo_word(rec + 1).)
    let prg = [0u32, 1, 0, 2, 0, 3];
    let lay = Meta { prg_len: prg.len() as u32, ..Default::default() };
    // Three waiting slots: boxes 0..2, box 2 (and a stale third past its n), boxes 3..5.
    let jobs = [(2, 0), (1, 2), (2, 3)].map(|(n, base)| FormulaJob { packed: FormulaJob::pack(0, n, base), ..Default::default() });
    let boxes = [0u32, 2, 2, 4, 0, 2].map(|rec| [0, 0, 0, 0, 0, 0, rec, 0]);
    let mut list = vec![0u32; 6];
    list.extend([0, 1, 2]);
    let (flay, fmem) = fpack(&gpu, &jobs, &list, &boxes);
    let mut ctl = [0u32; 16];
    ctl[3] = 3; // F_PARKED
    ctl[7] = 2; // F_K
    // (Counts left from a round before: cleared.)
    let mut words = vec![0u32; RES_AT];
    words[..16].copy_from_slice(&ctl);
    words[16..16 + 32].fill(7);
    let fatom = storage(&gpu, &words);
    let fargs = storage(&gpu, &[0u32; frame::FORMULA_ARGS_BYTES as usize / 4]);
    compute(
        &gpu,
        &text,
        &["fplan_bin", "fbin_count", "fplan_groups", "fbin_scatter"],
        &[(4, storage(&gpu, &prg)), (7, uniform(&gpu, lay)), (49, flay), (50, fmem.clone()), (52, fatom.clone()), (54, fargs.clone())],
    );
    let w = |b: &wgpu::Buffer, at: u64, n: u64| -> Vec<u32> { cast_slice(&gpu.read(b, 4 * at, 4 * n)).to_vec() };
    assert_eq!(w(&fatom, 16, 4), [2, 2, 0, 0], "counts by group: boxes 0 and 4, 1 and 2; box 3 of no group's formula");
    assert_eq!(w(&fatom, 48, 4), [0, 2, 4, 4], "each group's run of fbin");
    assert_eq!(w(&fatom, 80, 4), [2, 4, 4, 4], "each run filled");
    assert_eq!(w(&fatom, 5, 1), [32], "pieces per box reach F_MOST for six reserved slots");
    let at = |o: u64| o / 4;
    assert_eq!(w(&fargs, at(frame::F_BIN_ARGS), 3), [1, 1, 1], "a thread a box the walk could keep");
    assert_eq!(w(&fargs, at(frame::F_GROUP_ARGS), 3), [1, 1, 1], "group 0: 2 boxes of 32 pieces");
    assert_eq!(w(&fargs, at(frame::F_GROUP_ARGS) + 4, 3), [1, 1, 1]);
    assert_eq!(w(&fargs, at(frame::F_GROUP_ARGS) + 8, 3), [0, 0, 1], "a group with no boxes: no march");
    let job_words = jobs.len() * size_of::<FormulaJob>() / 4;
    let bin_at = (job_words + list.len() + 32 + 8 * boxes.len()) as u64;
    let mut bins = w(&fmem, bin_at, 4);
    bins[..2].sort_unstable();
    bins[2..].sort_unstable();
    assert_eq!(bins, [0, 4, 1, 2]);
}

#[test]
fn a_formula_cap_left_for_another_round_bounds_settling_at_the_cut() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else { return };
    let text = frame::lit_formula_march(false, &ink_viewport::shapes::none(), ink_viewport::shapes::Cross::Sampling, 0)
        + r#"
        @compute @workgroup_size(1)
        fn check_deferred_cap() {
            fslot = 0u;
            clip_t = 2.0;
            best = 12.0;
            unsure_from = 1e30;
            band_from = 1e30;
            atomicStore(&fatom[F_BLOCKS], 0u);
            atomicStore(&fatom[F_PARKED], 0u);
            atomicStore(&fatom[F_N + 1u], 0u);
            park_begin((fjob_flags(0u) & F_MARCHED) != 0u, false);
            for (var k = 0u; k < 6u; k++) {
                park_offer(0u, 10u + k, 3.0 + f32(k / 2u), vec3f(0.0), 1.0, true, false);
            }
            park_offer(1u, 3u, 9.0, vec3f(0.0), 1.0, true, true);
            park_offer(1u, 0u, 9.0, vec3f(0.0), 1.0, true, true);
            park_offer(0u, 2u, 9.0, vec3f(0.0), 1.0, true, true);
            park_offer(0u, 1u, 9.0, vec3f(0.0), 1.0, true, true);
            park_offer(0u, 4u, 8.0, vec3f(0.0), 1.0, true, true);
            park_offer(0u, 5u, 10.0, vec3f(0.0), 1.0, true, true);
            park(12.0, 0u);
        }
        "#;
    let lit = Lit { slice: [0.0, 0.0, -1.0, -2.0], ..Lit::zeroed() };
    let round = Round { head: [0, 1, 0, u32::MAX], ..Default::default() };
    let (flay, fmem) = fpack(&gpu, &[FormulaJob::default()], &[0u32; 3], &[[0u32; 8]; 4]);
    let box_off = (size_of::<FormulaJob>() / 4 + 3 + 32) * 4;
    let fatom = fatom_buf(&gpu, &[0u32; 16], &[[0u32; 4]; 4]);
    let lay = Meta { prg_len: 1, ..Default::default() };
    let bindings = [
        (0, uniform(&gpu, camera())),
        (1, storage(&gpu, &[0u32; 4])),
        (4, storage(&gpu, &[0u32])),
        (7, uniform(&gpu, lay)),
        (20, uniform(&gpu, lit)),
        (21, storage(&gpu, &[Seen::default()])),
        (40, uniform(&gpu, round)),
        (41, storage(&gpu, &[0u32])),
        (42, storage(&gpu, &[0u32; 81])),
        (49, flay),
        (50, fmem.clone()),
        (52, fatom),
    ];
    for (recs, q, cursor) in [([0, 1, 2, 4], 2.0, (9.0, 1, 0, 5)), ([3, 5, 10, 11], 4.0, (3.0, 0, 11, 1)), ([12, 13, 14, 15], 1e30, (3.0, 0, 11, 1))] {
        compute(&gpu, &text, &["check_deferred_cap", "fsettle"], &bindings);
        let kept: [[u32; 8]; 4] = bytemuck::pod_read_unaligned(&gpu.read(&fmem, box_off as u64, 128));
        let mut ids = kept.map(|b| b[6] & 0x3fffffff);
        ids.sort_unstable();
        assert_eq!(ids, recs);
        let saved: FormulaJob = bytemuck::pod_read_unaligned(&gpu.read(&fmem, 0, size_of::<FormulaJob>() as u64));
        assert_eq!(saved.q, q);
        assert_eq!((saved.dtin, saved.dinst, saved.drec, saved.flags()), cursor);
    }
}

#[test]
fn fitted_cut_checks_crossings_before_the_cut_and_thin_material_after_it() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else { return };
    let text = frame::first_hit(&frame::Switches::default())
        + r#"
        @group(0) @binding(60) var<storage, read_write> result: array<u32>;
        @compute @workgroup_size(1)
        fn check_cut() {
            budget = 48u;
            thin = THIN;
            cap_pending = true;
            for (var i = 0u; i < 3u; i++) {
                _ = solve(2u * i, vec3f(0.0), vec3f(1.0, 0.0, 0.0), false, 1e30);
                result[i] = u32(start_in);
            }
        }
        "#;
    let dst = storage(&gpu, &[0u32; 3]);
    let mut geo: Vec<u32> = cast_slice(&[[257u32 | (2u32 << 16), 0], [257 | (2 << 16), 2], [257 | (2 << 16), 4]]).to_vec();
    let surf_at = geo.len() as u32;
    let plane_x = 1u32 | (2u32 << 4); // c0 stored (bit 0), gx = +1 (unit bit 1)
    geo.extend_from_slice(&[plane_x, 5e-6f32.to_bits(), plane_x, (-5e-5f32).to_bits(), plane_x, (-0.5f32).to_bits()]);
    let lay = Meta { prg_len: surf_at, surf: surf_at, ..Default::default() };
    compute(&gpu, &text, &["check_cut"], &[(4, storage(&gpu, &geo)), (7, uniform(&gpu, lay)), (60, dst.clone())]);
    let caps: [u32; 3] = bytemuck::pod_read_unaligned(&gpu.read(&dst, 0, dst.size()));
    assert_eq!(caps, [0, 0, 1]);
}

#[test]
fn an_unsound_grid_still_samples_and_differentiates() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else { return };
    use ink_viewport::{compiled::PRELUDE, grids};
    let grid = grids::Grid::new([0.0; 3], 0.5, [3, 1, 1], vec![1.0, 3.0, 1e20]);
    assert!(grid.unsound().is_some());
    let words = grids::words(&[grid], 0);
    assert_eq!(words[3], 0);
    let entry = r#"
        @group(0) @binding(0) var<storage, read> prg: array<u32>;
        @group(0) @binding(1) var<storage, read_write> result: vec4f;
        fn geo_word(i: u32) -> u32 { return prg[i]; }
        fn fence_word() -> u32 { return 0u; }
        @compute @workgroup_size(1)
        fn check_grid() {
            let p = vec3f(0.25, 0.0, 0.0);
            result = vec4f(grid_value(0u, 0u, p), grid_value(0u, 1u, p),
              grid_range(0u, 0u, vec2f(p.x), vec2f(0.0), vec2f(0.0)));
        }
    "#;
    let text = [entry, PRELUDE, &grids::wgsl(0)].concat();
    let dst = storage(&gpu, &[0f32; 4]);
    compute(&gpu, &text, &["check_grid"], &[(0, storage(&gpu, &words)), (1, dst.clone())]);
    let seen: [f32; 4] = bytemuck::pod_read_unaligned(&gpu.read(&dst, 0, dst.size()));
    assert_eq!(seen, [2.0, 4.0, -1e19, 1e19]);
}

#[test]
fn occlusion_weights_the_nearer_hit_even_if_its_body_is_visited_second() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else { return };
    let text = frame::first_hit(&frame::Switches::default()) + include_str!("../../src/lit/common.wgsl") + include_str!("../../src/lit/ao.wgsl");
    let leaf = |a| TNode { a, b: u32::MAX, lo: [-1.0, -1.0, 1.0], hi: [1.0, 1.0, 8.0] };
    let root = TNode { a: 1, b: 2, ..leaf(0) };
    let body = |z: f32| {
        let mut inst = instance();
        inst.m[0][3] = 1.0;
        inst.m[1][3] = 1.0;
        inst.m[2][3] = 1.0 - z;
        inst.n = [2.0; 4];
        inst.depth = 1;
        inst.la = 255;
        inst
    };
    let mut lit = Lit::zeroed();
    lit.eps = 0.002;
    let round = Round { head: [0, 1, 0, u32::MAX], ..Default::default() };
    let run = |nodes: &[TNode], bodies: &[GpuInst], lit: Lit, mut seen: Seen| {
        seen.sun = 1;
        let gbuf = storage(&gpu, &[seen]);
        let mut geo = vec![256u32 | (1u32 << 16)];
        let tree_at = geo.len() as u32;
        geo.extend_from_slice(&[1u32 << 5, 0, 1u32 << 28]);
        let surf_at = geo.len() as u32;
        geo.extend_from_slice(&[0u32; 4]);
        let lay = Meta { prg_len: tree_at, tree: tree_at, surf: surf_at, ..Default::default() };
        compute(
            &gpu,
            &text,
            &["ao"],
            &[
                (0, uniform(&gpu, camera())),
                (1, storage(&gpu, nodes)),
                (2, storage(&gpu, bodies)),
                (4, storage(&gpu, &geo)),
                (7, uniform(&gpu, lay)),
                (20, uniform(&gpu, lit)),
                (21, gbuf.clone()),
                (40, uniform(&gpu, round)),
                (41, storage(&gpu, &[0u32])),
            ],
        );
        bytemuck::pod_read_unaligned::<Seen>(&gpu.read(&gbuf, 0, gbuf.size())).sun
    };
    let seen = Seen { t: 1.0, n: [0.0, 0.0, 1.0], inst: 0, ..Default::default() };
    let bodies = [body(6.0), body(2.0)];
    let (far_first, near_first) = (run(&[root, leaf(0), leaf(1)], &bodies, lit, seen), run(&[root, leaf(1), leaf(0)], &bodies, lit, seen));
    assert_eq!(far_first, near_first, "the BVH order must not change the weighting");
    let d = (2.0 - lit.eps - 9.6e-7) / (5000.0 * lit.eps);
    let weight = (255.0 * (1.0 - d * d * (3.0 - 2.0 * d)) + 0.5) as u32;
    assert_eq!(far_first, 1 | (weight << 8));

    let mut big = vec![root; 109];
    for (i, node) in big.iter_mut().enumerate() {
        *node = if i < 54 { TNode { a: (2 * i + 1) as u32, ..root } } else { leaf(1) };
    }
    assert_eq!(run(&big, &bodies, lit, seen), 1);

    lit.flags = 4;
    lit.centre[3] = 100.0;
    lit.slice = [0.0, 0.0, 1.0, -1.0];
    let floor = Seen { inst: -1, ..Default::default() };
    assert_eq!(run(&[leaf(0)], &[body(1.0)], lit, floor), 1 | (weight << 8));
}

#[test]
fn sheets_keep_the_nearest_faces_and_only_merge_faces_of_the_same_instance() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else { return };
    // (A slab's two faces in place of the body's walk: where its formula would have been left
    // unsure or passed a band, and a crossing left unsure a little past the first face.)
    let walk = "sheet_walk(u32(ii), d, kept.x, &faces);";
    let own = include_str!("../../src/lit/sheets.wgsl");
    assert!(own.contains(walk), "the clear walls' walk of a body");
    let own = own.replace(walk, "test_crossing(u32(ii), d, &faces);");
    let crossing = r#"
        fn test_crossing(ii: u32, d: vec3f, f: ptr<function, Faces>) {
          let front = insts[ii].m2.w;
          let unsure = insts[ii].m0.w;
          let band = insts[ii].m1.w;
          if unsure > 0.0 { unsure_from = min(unsure_from, unsure); }
          if band > 0.0 { band_from = min(band_from, band); }
          if unsure < 0.0 { unsure_from = min(unsure_from, front + 1e-3 - unsure); }
          if front < s_far { keep_face(f, front, -d, ii, -1, d); }
          if front + 1.0 < s_far { keep_face(f, front + 1.0, d, ii, 1, d); }
        }
    "#;
    let text = frame::lit_changing(false, &own, None) + crossing;
    let slab = |front, unsure, band| {
        let mut inst = instance();
        (inst.m[2][3], inst.m[0][3], inst.m[1][3]) = (front, unsure, band);
        inst
    };
    let run = |slabs: &[GpuInst], order: &[u32]| {
        let leaf = |a| TNode { a, b: u32::MAX, lo: [-1.0, -1.0, -64.0], hi: [1.0; 3] };
        let mut nodes = vec![leaf(*order.last().unwrap()); order.len() * 2 - 1];
        for (i, &a) in order[..order.len() - 1].iter().enumerate() {
            nodes[2 * i] = TNode { a: (2 * i + 1) as u32, b: 0, ..leaf(a) };
            nodes[2 * i + 1] = leaf(a);
        }
        let veil = storage(&gpu, &[0u32; 8]);
        let lit = Lit { clear: 0, ..Lit::zeroed() };
        let seen = Seen { flags: 1, inst: -1, ..Default::default() };
        let gbuf = storage(&gpu, &[seen]);
        let round = Round { head: [0, 1, 0, u32::MAX], ..Default::default() };
        let mut table_words: Vec<u32> = cast_slice(&nodes).to_vec();
        let irec_at = table_words.len() as u32;
        table_words.extend_from_slice(cast_slice(&vec![[2u32, 0, 0, 0]; slabs.len()]));
        let looks_at = table_words.len() as u32;
        table_words.extend_from_slice(&[0u32; 8]);
        let lay = Meta { irec: irec_at, looks: looks_at, ..Default::default() };
        compute(
            &gpu,
            &text,
            &["sheets"],
            &[
                (0, uniform(&gpu, camera())),
                (1, storage(&gpu, &table_words)),
                (2, storage(&gpu, slabs)),
                (7, uniform(&gpu, lay)),
                (20, uniform(&gpu, lit)),
                (21, gbuf.clone()),
                (25, veil.clone()),
                (40, uniform(&gpu, round)),
                (41, storage(&gpu, &[0u32])),
                (42, storage(&gpu, &[0u32; 81])),
            ],
        );
        let flags: Seen = bytemuck::pod_read_unaligned(&gpu.read(&gbuf, 0, gbuf.size()));
        assert_eq!(flags.flags, seen.flags, "sheet uncertainty belongs to the veil");
        bytemuck::pod_read_unaligned::<[u32; 8]>(&gpu.read(&veil, 0, veil.size()))
    };
    let nine: Vec<_> = (0..9).map(|i| slab(2.0 + 3.0 * i as f32, 0.0, 0.0)).collect();
    let far_first = run(&nine, &[8, 7, 6, 5, 4, 3, 2, 1, 0]);
    assert_eq!((f32::from_bits(far_first[3]), far_first[7]), (2.0, 0));
    assert_eq!(far_first, run(&nine, &[0, 1, 2, 3, 4, 5, 6, 7]));

    let close = run(&[slab(2.0, 0.0, 0.0), slab(2.001, 0.0, 0.0)], &[1, 0]);
    assert_eq!((f32::from_bits(close[3]), close[7]), (2.0, 0));
    assert!((f32::from_bits(close[4]) - 0.93f32.powi(4)).abs() < 1e-6, "both crossings of both instances contribute");

    for (unsure, band) in [(2.0, 0.0), (0.0, 1.9)] {
        let hit = run(&[slab(2.0, unsure, band)], &[0]);
        assert_eq!((f32::from_bits(hit[3]), hit[7]), (2.0, 0x40000000));
    }
    let later = run(&[slab(2.0, -0.1, 0.0)], &[0]);
    assert_eq!(later[7], 0, "a crossing 0.1 mm after the first face cannot make the first face unsure");
}

#[test]
fn veil_shader_records_have_the_same_layout() {
    let sheets = frame::lit_changing(false, include_str!("../../src/lit/sheets.wgsl"), None);
    let viewer = include_str!("../../src/viewer/shade.wgsl");
    let show = include_str!("../../src/viewer/show.wgsl");
    for text in [sheets.as_str(), viewer, show] {
        let module = naga::front::wgsl::parse_str(text).unwrap_or_else(|e| panic!("{}", e.emit_to_string(text)));
        let veil = module.global_variables.iter().find(|(_, var)| var.name.as_deref() == Some("veil")).unwrap().1;
        let naga::TypeInner::Array { base, stride, .. } = module.types[veil.ty].inner else { panic!("veil must be an array") };
        let naga::TypeInner::Struct { members, span } = &module.types[base].inner else { panic!("veil must hold records") };
        let mut layout = naga::proc::Layouter::default();
        layout.update(module.to_ctx()).unwrap();
        assert_eq!((u64::from(stride), u64::from(*span)), (ink_viewport::lit::VEIL_BYTES, 32));
        assert_eq!(layout[base].alignment, naga::proc::Alignment::SIXTEEN);
        assert_eq!(members.iter().map(|m| (m.name.as_deref().unwrap(), m.offset)).collect::<Vec<_>>(), [("glare", 0), ("front_t", 12), ("tint", 16), ("front_inst", 28)]);
        if text == viewer {
            let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(&module).unwrap();
            naga::back::spv::write_vec(&module, &info, &Default::default(), None).unwrap();
            naga::back::msl::write_string(&module, &info, &Default::default(), &Default::default()).unwrap();
            let (options, pipeline) = (naga::back::hlsl::Options::default(), naga::back::hlsl::PipelineOptions::default());
            naga::back::hlsl::Writer::new(&mut String::new(), &options, &pipeline).write(&module, &info, None).unwrap();
        }
    }
}

#[test]
fn unfinished_pixels_ignore_old_colours_and_history_is_allocated_on_demand() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else { return };
    use ink_viewport::viewer::shade::{Keep, Shade};
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut shade = Shade::new(&gpu.device, format);
    let cam = uniform(&gpu, camera());
    let image = storage(&gpu, &[0xff0000ffu32]);
    let seen = storage(&gpu, &[Seen::default()]);
    let veil = storage(&gpu, &[0u32; 8]);
    let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let target_view = target.create_view(&Default::default());
    let read = ink_viewport::readback::landing(&gpu.device, 4);
    let draw = |shade: &mut Shade, keep| {
        let mut enc = gpu.device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
                })],
                ..Default::default()
            });
            shade.draw(&gpu.queue, &mut pass, (1, 1), true, [[0.0; 3]; 4], 1.0, (0.0, 0.0), None, keep);
        }
        enc.copy_texture_to_buffer(target.as_image_copy(), wgpu::TexelCopyBufferInfo { buffer: &read, layout: Default::default() }, target.size());
        ink_viewport::readback::fetch(&gpu.device, &gpu.queue, enc, &read)
    };
    shade.bind(&gpu.device, [&cam, &seen, &veil, &image], 0, false);
    assert_eq!(shade.history_bytes(), 0);
    assert_eq!(draw(&mut shade, Keep::Nothing), [255, 0, 0, 255]);
    shade.bind(&gpu.device, [&cam, &seen, &veil, &image], 1, false);
    assert_eq!(draw(&mut shade, Keep::Remember), [255, 0, 0, 255]);
    let refused = frame::lit(
        false,
        r#"
        @compute @workgroup_size(64)
        fn refuse_paint(@builtin(local_invocation_index) lane: u32) {
            begin_group(lane, 0u);
            if lane == 0u {
                begin_work();
                halt = RAN_OUT;
                end_work(0u);
            }
            end_group();
        }
    "#,
    );
    compute(
        &gpu,
        &refused,
        &["refuse_paint"],
        &[(20, uniform(&gpu, Lit::zeroed())), (21, seen.clone()), (40, uniform(&gpu, Round { head: [0, 1, 0, u32::MAX], ..Default::default() })), (42, storage(&gpu, &[0u32; 81]))],
    );
    let incomplete = draw(&mut shade, Keep::Before([[0.0; 3]; 4]));
    assert_eq!(incomplete, [153, 161, 173, 255]);
    shade.bind(&gpu.device, [&cam, &seen, &veil, &image], 0, false);
    assert_eq!(shade.history_bytes(), 0);
    assert_eq!(draw(&mut shade, Keep::Nothing), incomplete);
    let pixels_4k = 3840 * 2160;
    if Shade::can_keep(&gpu.device, pixels_4k) {
        let bytes = || gpu.device.get_internal_counters().hal.buffer_memory.read();
        let before = bytes();
        shade.bind(&gpu.device, [&cam, &seen, &veil, &image], pixels_4k, false);
        let held = shade.history_bytes();
        assert_eq!(held, 265_420_800);
        let after = bytes();
        if after != 0 {
            assert_eq!(after - before, held as isize);
        }
        shade.unbind();
        gpu.wait();
        assert_eq!(shade.history_bytes(), 0);
        assert_eq!(bytes(), before);
        eprintln!("4K reprojection buffer: {held} bytes, released on unbind");
    }
}

/// Two window pixels, the eye still: a part seen at the right pixel is seen at the left one next
/// (it moved 2 along -x). Carried back by its rigid motion, the left pixel finds the part's own
/// colour kept from before; without the motion it finds the sky there and keeps nothing; a part
/// whose shape changes with time (`NOT_RIGID`) keeps nothing either.
#[test]
fn a_moved_part_finds_its_own_history_by_its_rigid_motion() {
    let _one = one_at_a_time();
    let Some(gpu) = host_gpu() else { return };
    use ink_viewport::viewer::shade::{Keep, Shade, rigid_motion};
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut shade = Shade::new(&gpu.device, format);
    let cam = uniform(&gpu, Cam { width: 2, height: 1, ..camera() });
    let image = storage(&gpu, &[0u32; 2]);
    let seen = storage(&gpu, &[Seen::default(); 2]);
    let veil = storage(&gpu, &[0u32; 16]);
    let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width: 2, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let target_view = target.create_view(&Default::default());
    let read = ink_viewport::readback::landing(&gpu.device, 256);
    // The eye at z = 1 looking down -z; the window's two pixels see (-1, 0, 0) and (1, 0, 0), sqrt 2 away.
    let eye = [0.0, 0.0, 1.0];
    let axes = [eye, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, -1.0]];
    let (sky, part) = (Seen { t: 3.0e38, inst: -1, ..Default::default() }, Seen { t: 2f32.sqrt(), inst: 0, ..Default::default() });
    let (red, green, blue) = (0x0000ffu32, 0x00ff00u32, 0xff0000u32);
    let picture = |colours: [u32; 2], seen_now: [Seen; 2]| {
        gpu.queue.write_buffer(&image, 0, cast_slice(&colours));
        gpu.queue.write_buffer(&seen, 0, cast_slice(&seen_now));
    };
    let draw = |shade: &mut Shade, keep| -> [u8; 8] {
        let mut enc = gpu.device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
                })],
                ..Default::default()
            });
            shade.draw(&gpu.queue, &mut pass, (2, 1), true, axes, 1.0, (0.0, 0.0), None, keep);
        }
        let layout = wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(256), rows_per_image: Some(1) };
        enc.copy_texture_to_buffer(target.as_image_copy(), wgpu::TexelCopyBufferInfo { buffer: &read, layout }, target.size());
        ink_viewport::readback::fetch(&gpu.device, &gpu.queue, enc, &read)[..8].try_into().unwrap()
    };
    shade.bind(&gpu.device, [&cam, &seen, &veil, &image], 2, false);
    let (was, now) = ([1.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0], [1.0, 0.0, 0.0, -1.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
    let mut moved = |motion: Option<&[[f32; 12]]>| {
        picture([blue, red], [sky, part]);
        assert_eq!(draw(&mut shade, Keep::Remember), [0, 0, 255, 255, 255, 0, 0, 255]);
        picture([green, blue], [part, sky]);
        shade.set_motion(&gpu.device, &gpu.queue, motion);
        shade.bind(&gpu.device, [&cam, &seen, &veil, &image], 2, false);
        draw(&mut shade, Keep::Before(axes))
    };
    let carried = moved(Some(&rigid_motion(&[was], &[now], &[false], eye, eye)));
    let [r, g, b, a, ..] = carried;
    assert!(r > 20 && g < 220 && b > 20 && a == 255, "the red kept from before, held within the green and blue about it: {carried:?}");
    assert_eq!(moved(None)[..4], [0, 255, 0, 255], "the sky was there before: nothing kept");
    assert_eq!(moved(Some(&rigid_motion(&[was], &[now], &[true], eye, eye)))[..4], [0, 255, 0, 255], "a part changing shape starts afresh");
}
