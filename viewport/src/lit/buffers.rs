use super::compile::{
    Formula, GROUND_CAST_B, LazyPass, Marches, PROOF_OVER_BUDGET, Parallel, Pass, SCENE_B, Sheets, Slot, SplitSheets, Texts, Walk, fill_lazy, formula_marches, formula_normal,
    formula_pass, formula_pool, formula_rounds, formula_settle, formula_stages, geo_bindings, interpreted, lamp_text, make_pass, moving_eye_lazy, pipeline_pass, pipeline_pass_as,
    ranged, sheet_formulas, sheets_fast_lazy, sheets_pass, walk_pass, walk_passes, with_spill_binding,
};
use super::looks::Tables;
use super::prep::Workers;
use super::shots::{Cam, Lit};
use super::{FORMULA_CARRIED, FORMULA_SLOTS, GBUF_BYTES, IMAGE_BYTES, LEFT_BYTES, Passes, SUM_BYTES, VEIL_BYTES, ground, left_words, pre, shots, studio};
use crate::frame;
use crate::scene::Scene;
use crate::shapes::{self, Cross};
use wgpu::BufferUsages as U;

// formula_walk.wgsl F_KMOST. A round leases one block per slot, then resets F_BLOCKS.
pub(super) const BOXES_PER_SLOT: u64 = 31;

pub fn fits(device: &wgpu::Device, what: &str, bytes: u64, bound: bool) -> Result<(), String> {
    let l = device.limits();
    let mb = |b: u64| b as f64 / 1e6;
    if bytes > l.max_buffer_size {
        return Err(format!("{what} needs a buffer of {:.0} MB and this GPU allows {:.0} MB (max_buffer_size)", mb(bytes), mb(l.max_buffer_size)));
    }
    if bound && bytes > l.max_storage_buffer_binding_size {
        return Err(format!(
            "{what} is {:.0} MB and this GPU lets a shader see {:.0} MB of one buffer (max_storage_buffer_binding_size)",
            mb(bytes),
            mb(l.max_storage_buffer_binding_size)
        ));
    }
    Ok(())
}

pub(super) fn upload_geo_hi(device: &wgpu::Device, queue: &wgpu::Queue, hi_words: &[u32]) -> Result<(wgpu::Texture, wgpu::TextureView, u64), String> {
    let make_tex = |label, width, height, layers| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: layers },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Uint,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        })
    };
    let make_view = |tex: &wgpu::Texture| tex.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() });
    if hi_words.is_empty() {
        let alloc_layers = 2.min(device.limits().max_texture_array_layers.max(1));
        let tex = make_tex("the scene's geometry overflow (empty)", 1, 1, alloc_layers);
        queue.write_texture(
            tex.as_image_copy(),
            &[0u8; 16],
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(16), rows_per_image: Some(1) },
            wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
        );
        let view = make_view(&tex);
        return Ok((tex, view, alloc_layers as u64 * 16));
    }
    let w = frame::GEO_TEX_WIDTH;
    let max_h = frame::GEO_TEX_HEIGHT;
    let texels = hi_words.len().div_ceil(4);
    let layer_texels = (w * max_h) as usize;
    let layers = texels.div_ceil(layer_texels) as u32;
    let max_layers = device.limits().max_texture_array_layers;
    if layers > max_layers {
        return Err(format!("the scene's overflow geometry needs {layers} layers of 16 MB and this GPU allows {max_layers} (max_texture_array_layers)"));
    }
    // wgpu's GLES backend maps a 1-layer 2D texture to GL_TEXTURE_2D instead of
    // GL_TEXTURE_2D_ARRAY, making a D2Array view read as all zeros. Allocating at
    // least 2 layers guarantees a real 2D array target on every backend.
    let alloc_layers = layers.max(2).min(max_layers);
    let h = if layers > 1 { max_h } else { texels.div_ceil(w as usize) as u32 };
    let tex = make_tex("the scene's geometry overflow", w, h, alloc_layers);
    let layer_words = (w * h * 4) as usize;
    let mut pad: Vec<u32> = Vec::new();
    for l in 0..layers {
        let start = l as usize * layer_texels * 4;
        let end = (start + layer_words).min(hi_words.len());
        let src = if end - start == layer_words {
            &hi_words[start..end]
        } else {
            pad.clear();
            pad.extend_from_slice(&hi_words[start..end]);
            pad.resize(layer_words, 0);
            &pad[..]
        };
        queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &tex, mip_level: 0, origin: wgpu::Origin3d { x: 0, y: 0, z: l }, aspect: wgpu::TextureAspect::All },
            bytemuck::cast_slice(src),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 16), rows_per_image: Some(h) },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
    }
    let view = make_view(&tex);
    Ok((tex, view, w as u64 * h as u64 * alloc_layers as u64 * 16))
}

impl Passes {
    pub fn new_for(device: &wgpu::Device, queue: &wgpu::Queue, s: &Scene, tables: &Tables, pixels: u64, checked: bool, march_now: shapes::March) -> Result<Passes, String> {
        Passes::new_with_studio(device, queue, s, tables, pixels, 0, checked, march_now, interpreted(), Some(studio::StudioPreset::Lightbox))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new_as(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        s: &Scene,
        tables: &Tables,
        pixels: u64,
        jobs: u64,
        checked: bool,
        march_now: shapes::March,
        interp: bool,
    ) -> Result<Passes, String> {
        Passes::new_with_geo_cap_and_studio(device, queue, s, tables, pixels, jobs, checked, march_now, interp, frame::GEO_BANK0_MAX_WORDS, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new_with_studio(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        s: &Scene,
        tables: &Tables,
        pixels: u64,
        jobs: u64,
        checked: bool,
        march_now: shapes::March,
        interp: bool,
        studio: Option<studio::StudioPreset>,
    ) -> Result<Passes, String> {
        Passes::new_with_geo_cap_and_studio(device, queue, s, tables, pixels, jobs, checked, march_now, interp, frame::GEO_BANK0_MAX_WORDS, studio)
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new_with_geo_cap(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        s: &Scene,
        tables: &Tables,
        pixels: u64,
        jobs: u64,
        checked: bool,
        march_now: shapes::March,
        interp: bool,
        geo_bank0_cap_words: u32,
    ) -> Result<Passes, String> {
        Passes::new_with_geo_cap_and_studio(device, queue, s, tables, pixels, jobs, checked, march_now, interp, geo_bank0_cap_words, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new_with_geo_cap_and_studio(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        s: &Scene,
        tables: &Tables,
        pixels: u64,
        _jobs: u64,
        checked: bool,
        march_now: shapes::March,
        interp: bool,
        geo_bank0_cap_words: u32,
        studio_preset: Option<studio::StudioPreset>,
    ) -> Result<Passes, String> {
        let prg_len = s.meta.len() as u32;
        let tree_at = prg_len;
        let surf_at = tree_at + s.tree.len() as u32;
        let mut geo_words: Vec<u32> = Vec::with_capacity(s.meta.len() + s.tree.len() + s.surf.len());
        geo_words.extend_from_slice(&s.meta);
        geo_words.extend_from_slice(&s.tree);
        geo_words.extend_from_slice(bytemuck::cast_slice(&s.surf));
        let max_bind = device.limits().max_storage_buffer_binding_size.min(device.limits().max_buffer_size);
        let geo_split = frame::geo_split_words(geo_words.len(), max_bind, geo_bank0_cap_words);
        // The boolean DAGs in 64 registers (`OPS_REG64`) where every one fits, in the words
        // uploaded alone: the scene's own as they were (WFH_OPS_REG64=0: never).
        let ops_reg64 = std::env::var("WFH_OPS_REG64").map_or(true, |v| v != "0") && s.upload_reg64(bytemuck::cast_slice_mut(&mut geo_words[..geo_split as usize]));
        let bank0 = &geo_words[..geo_split as usize];
        let bank_hi = &geo_words[geo_split as usize..];
        let has_geo_hi = !bank_hi.is_empty();
        fits(device, "the scene's geometry bank 0", (bank0.len() * 4) as u64, true)?;
        let (geo_hi, geo_hi_view, geo_hi_bytes) = upload_geo_hi(device, queue, bank_hi)?;
        let mut moment_pad_lo = [0u32; 3];
        let mut moment_pad_hi = [0u32; 3];
        if let Some(m) = &s.moving {
            let m_start = s.moment_at as usize;
            let m_len = m.moment_words();
            let split = geo_split as usize;
            if m_start + m_len > split {
                let hi_start = m_start.max(split) - split;
                let align_start = (hi_start & !3) + split;
                for (i, pad) in moment_pad_lo.iter_mut().enumerate() {
                    let g = align_start + i;
                    if g < m_start && g < geo_words.len() {
                        *pad = geo_words[g];
                    }
                }
                let m_end = m_start + m_len;
                for (i, pad) in moment_pad_hi.iter_mut().enumerate() {
                    let g = m_end + i;
                    if g < geo_words.len() {
                        *pad = geo_words[g];
                    }
                }
            }
        }

        let tlas_words: &[u32] = bytemuck::cast_slice(&tables.trees);
        let irec_words: &[u32] = bytemuck::cast_slice(&tables.irec);
        let looks_words: &[u32] = bytemuck::cast_slice(&tables.looks);
        let sky_words: &[u32] = if studio_preset.is_some() { &[] } else { bytemuck::cast_slice(shots::sky_mirrored()) };
        let irec_at = tlas_words.len() as u32;
        let looks_at = irec_at + irec_words.len() as u32;
        let sky_at = looks_at + looks_words.len() as u32;
        // (The shaders read the tables in 16-byte rows: each part starts on one.)
        assert!([irec_at, looks_at, sky_at].iter().all(|&at| at % 4 == 0), "the tables' parts start on 16-byte rows");
        let mut table_words: Vec<u32> = Vec::with_capacity(tlas_words.len() + irec_words.len() + looks_words.len() + sky_words.len());
        table_words.extend_from_slice(tlas_words);
        table_words.extend_from_slice(irec_words);
        table_words.extend_from_slice(looks_words);
        table_words.extend_from_slice(sky_words);
        fits(device, "the scene's tables", (table_words.len() * 4) as u64, true)?;

        let studio = studio_preset.map(|preset| studio::StudioEnv::new(device, queue, preset));
        let made = |label: &str, bytes: &[u8], usage: U| crate::readback::upload(device, queue, label, if bytes.is_empty() { &[0; 16] } else { bytes }, usage);
        let empty = |label: &str, size: u64, usage: U| device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size, usage, mapped_at_creation: false });
        let layout = frame::Meta {
            aidx: s.meta_aidx,
            ops: s.meta_ops,
            prg_len,
            cell: s.cell,
            tree: tree_at,
            surf: surf_at,
            irec: irec_at,
            looks: looks_at,
            sky: sky_at,
            sum_at: pixels as u32,
            spare0: studio_preset.map_or(0, studio::StudioPreset::id),
            geo_split,
        };
        let tables_buf = made("the scene's tables", bytemuck::cast_slice(&table_words), U::STORAGE | U::COPY_DST);
        let geo = made("the scene's geometry", bytemuck::cast_slice(bank0), U::STORAGE | U::COPY_DST);
        let lay = made("the layout", bytemuck::bytes_of(&layout), U::UNIFORM | U::COPY_DST);
        fits(device, "the scene's instances", size_of_val(&s.inst[..]) as u64, true)?;
        let inst = made("instances", bytemuck::cast_slice(&s.inst), U::STORAGE | U::COPY_DST);
        let round = empty("the round", 64, U::UNIFORM | U::COPY_DST);
        let flay = empty("the formula pass's layout", size_of::<frame::FLay>() as u64, U::UNIFORM | U::COPY_DST);
        let left = empty("the pixels left unfinished", LEFT_BYTES + 16, U::STORAGE | U::COPY_SRC | U::COPY_DST);

        let build = frame::Build { fused: frame::fused(device, queue), geo_hi: has_geo_hi, ops_reg64, fast_f32: false };
        let has_moving = s.moving.is_some();
        let formula_boxes = s.marched > 0;
        let has_formulas = has_moving && formula_boxes;
        let mut notes = Vec::new();
        let (march_now, prep_failed) = if march_now == shapes::March::Proving && formula_boxes && s.moving.as_ref().is_some_and(|m| !m.can_speed_up(shapes::Held::Ranged)) {
            notes.push(PROOF_OVER_BUDGET.into());
            (shapes::March::Sampling, Some(shapes::March::Proving))
        } else {
            (march_now, None)
        };
        let parked = has_formulas && formula_pass();
        let inline_wgsl = (has_formulas && !parked).then(|| s.changing_wgsl());
        let walked = inline_wgsl.as_deref();
        let interp_enabled = (parked || !formula_boxes) && has_moving && s.interp.is_ok() && interp;
        let paint_interp = interp_enabled.then(|| crate::interp::wgsl(s.interp_text.with_spill_buf()));
        let ao_interp = interp_enabled.then(|| crate::interp::wgsl_for(s.interp_text, frame::PIXEL_LANES));
        let interp = paint_interp.filter(|_| parked);
        let texts = (parked || !formula_boxes).then(|| Texts::new(s, interp.is_some())).flatten().map(std::sync::Arc::new);
        let sheet_texts = texts.as_ref().and_then(|t| Sheets::of_model(s, tables, formula_boxes, paint_interp, t.clone())).map(std::sync::Arc::new);
        let sheets_of = |c: Cross| sheet_texts.as_ref().map(|t| t.marching(c));
        let formula_sheets = sheet_texts.as_ref().is_some_and(|t| t.boxes);
        let from_formulas: Vec<bool> = if formula_sheets {
            let windows = s.moving.iter().flat_map(|m| m.parts.iter().filter(|p| !p.bodies.is_empty()).map(|p| p.body));
            let bodies: std::collections::HashSet<u32> = s.fitted_refused.iter().map(|&(_, b)| b).chain(windows).collect();
            s.inst_body.iter().map(|b| bodies.contains(b)).collect()
        } else {
            Vec::new()
        };
        let has_sheet_formulas = sheet_formulas(&from_formulas, &tables.irec);
        // Defer compiling the heavy formula-marching clear-walls pass when no clear/ghosted body
        // needs it yet: avoids allocating 50-300+ MiB of permanent driver scratch VRAM on models
        // whose clear parts are fitted (or that have no clear formula parts). Nor is any wanted
        // before something clear or a ghost is drawn, where it is the one made ahead of every model (`make_ahead`): of a
        // new driver's shaders it takes longest, and any other would be made as that ghost is drawn.
        let ahead = tables.clear_instances == 0 && sheet_texts.is_none() && walked.is_none() && !build.geo_hi && build.ops_reg64 && !frame::compiles_in_turn(device);
        // In two where they are sampled: the pass that marches them all is then a proof's, or never made.
        let split = sheet_texts.as_ref().filter(|t| parked && t.boxes && t.interpreted()).map(|t| SplitSheets::new(build, t.marching(Cross::Sampling)));
        let split_now = split.as_ref().filter(|_| has_sheet_formulas && march_now == shapes::March::Sampling);
        let defer_sheets = ahead || split_now.is_some() || (parked && formula_sheets && !has_sheet_formulas);
        let first_cross = march_now.first();
        let later_cross = march_now.later();
        let has_walk_later = walked.is_some() && later_cross != first_cross;
        let has_sheets_later = sheet_texts.as_ref().is_some_and(|t| !t.same(first_cross, later_cross));
        // (The clear walls with no formula: none where a clear body is drawn from one, nor where
        // none is clear, for ghosts alone.)
        let lean = match (&sheet_texts, walked) {
            _ if tables.clear_instances == 0 => None,
            (Some(t), _) if t.boxes => (!has_sheet_formulas).then(|| t.painting()),
            (Some(t), _) => Some(Some(t.marching(first_cross))),
            (None, Some(_)) => None,
            (None, None) => Some(None),
        };
        let has_lean_sheets = lean.is_some() && formula_sheets;
        // (Nor is a resting one's made for ghosts alone; a moving one's is, as there are some: `moving_passes`.)
        let ghosts_alone = tables.clear_instances == 0 && sheet_texts.is_none() && walked.is_none();
        let sheets_fast = lean.or(ghosts_alone.then_some(None)).map(|text| sheets_fast_lazy(build, text));
        let solid_instances = s.inst.len().saturating_sub(tables.clear_instances);
        let lamp_fast = {
            let (own, extra): (String, &[u32]) =
                if solid_instances >= 128 && s.inst.len() < 65535 { (frame::lamp_fast_text(), &pre::EYE_BINDINGS) } else { (include_str!("lamp.wgsl").to_string(), &[]) };
            if parked {
                let b = geo_bindings([&SCENE_B[..], extra, &[40, 42, 49, 50, 52]].concat(), build.geo_hi);
                LazyPass::new("lamp_half", frame::lit_moving_parked_with(build, &own), b, true)
            } else {
                let b = geo_bindings([&SCENE_B[..], extra, &[40, 42]].concat(), build.geo_hi);
                LazyPass::new("lamp_half", frame::lit_moving_with(build, &own, None, Cross::Proof), b, true)
            }
        };
        let windows = s.moving.as_ref().is_some_and(|m| m.parts.iter().any(|p| !p.bodies.is_empty()));
        let ao_formula = ao_interp.map(String::as_str).or(walked).filter(|_| windows);
        let ao_texts = frame::ao_passes(build, studio.is_some(), ao_formula, s.marched < s.boxes);
        let ao_kept = ao_formula.is_none_or(crate::interp::is_wgsl);
        let paints = match paint_interp {
            Some(_) => Some(crate::interp::wgsl_for(s.interp_text.paint(), frame::PIXEL_LANES).clone()),
            None => s.moving.as_ref().map(|m| m.wgsl_paint()),
        };
        // (A grain reads `insts`, as paint does: the `//B:` lines, looks.rs `Finish`.)
        let grained = tables.grained();
        let shade_reads: &[u32] = match (has_moving, grained) {
            (true, _) => &[2, 4, 5],
            (false, true) => &[2],
            (false, false) => &[],
        };
        let studio_reads: &[u32] = if studio.is_some() { &[28, 29, 30, 33] } else { &[] };
        let shade_bindings = [&[0, 1, 7, 20, 21, 25, 26, 40, 41, 42][..], shade_reads, studio_reads].concat();
        let shade_march = if paint_interp.is_some() { Cross::Sampling } else { Cross::Proof };
        let unsure = LazyPass::new("tally_unsure", frame::lit(false, include_str!("unsure.wgsl")), vec![0, 20, 21, 42], true);

        // Pre-validate formula WGSL texts on CPU before launching parallel GPU compiles.
        let formula_spec = match (&texts, parked) {
            (Some(texts), true) => {
                let mut stage_specs = Vec::new();
                for st in formula_stages(march_now) {
                    let kept = interp.is_some() && !ranged(st.0);
                    let list = texts.of(st.0, interp)?;
                    let bins = texts.bins(st, interp);
                    stage_specs.push((st, list, bins, kept));
                }
                let normal_texts = match interp {
                    Some(_) => None,
                    None => Some(texts.of(Cross::Sampling, None)?),
                };
                Some((texts.clone(), stage_specs, normal_texts))
            }
            _ => None,
        };

        // Compile all eager pipelines concurrently (heaviest passes queued first to minimize makespan).
        let walk_sheets_slot = Slot::new();
        let ground_cast_slot = Slot::new();
        let ao_slots: Vec<Slot<Pass>> = (0..ao_texts.len()).map(|_| Slot::new()).collect();
        let walk_eye_slot = Slot::new();
        let formula_eye_again_slot = Slot::new();
        let walk_lamp_slot = Slot::new();
        let formula_lamp_again_slot = Slot::new();
        let walk_later_slot = Slot::new();
        let sheets_later_slot = Slot::new();
        let lean_sheets_slot = Slot::new();
        let formula_settle_slot = Slot::new();
        let formula_plan_slot = Slot::new();
        let formula_shared_march_slot: Slot<(Marches, Pass)> = Slot::new();
        let formula_marches_slots: Vec<Slot<Marches>> = formula_spec.as_ref().map_or(Vec::new(), |(_, specs, _)| (0..specs.len()).map(|_| Slot::new()).collect());
        let formula_normals_slot: Slot<Vec<Pass>> = Slot::new();
        let shade0_slot = Slot::new();
        let shade1_slot = Slot::new();
        let ground_shade_slot = Slot::new();
        let pre_slot = Slot::new();
        let plan_sheets_slot = Slot::new();

        let shared_interp_march =
            formula_spec.as_ref().is_some_and(|(_, specs, _)| interp.is_some() && specs.len() == 1 && specs[0].0 == (Cross::Sampling, 0) && specs[0].2.is_none());

        {
            let mut par = Parallel::new();
            if !defer_sheets {
                let st = sheets_of(first_cross).or(walked.filter(|_| !parked).map(|c| (c, first_cross, true)));
                let slot = &walk_sheets_slot;
                par.push(move || slot.set(sheets_pass(device, checked, build, st)));
            }
            for pass in split_now.iter().flat_map(|s| s.first().chain([&s.left[0]])) {
                par.push(pass.later(device, checked));
            }
            if studio.is_some() {
                let slot = &ground_cast_slot;
                par.push(move || {
                    slot.set(pipeline_pass(device, checked, "ground_cast", frame::ground_text(build), geo_bindings(GROUND_CAST_B.to_vec(), build.geo_hi)));
                });
            }
            for (text, slot) in ao_texts.into_iter().zip(&ao_slots) {
                par.push(move || {
                    let bindings = geo_bindings(vec![0, 1, 2, 4, 5, 7, 20, 21, 40, 41], build.geo_hi);
                    slot.set(pipeline_pass_as(device, checked, "ao", text, bindings, ao_kept));
                });
            }
            {
                let slot = &walk_eye_slot;
                par.push(move || slot.set(walk_pass(device, checked, build, "eye", &frame::eye_text(), walked, first_cross, parked)));
            }
            if formula_spec.is_some() {
                let walk_b = geo_bindings([&SCENE_B[..], &[40, 41, 42, 49, 50, 52]].concat(), build.geo_hi);
                let eye_b = walk_b.clone();
                let eye_slot = &formula_eye_again_slot;
                par.push(move || {
                    eye_slot.set(pipeline_pass(device, checked, "eye_again", frame::lit_parked_with(build, include_str!("eye.wgsl")), eye_b));
                });
                let lamp_slot = &formula_lamp_again_slot;
                par.push(move || {
                    lamp_slot.set(pipeline_pass(device, checked, "lamp_again", frame::lit_parked_with(build, include_str!("lamp.wgsl")), walk_b));
                });
            }
            {
                let slot = &walk_lamp_slot;
                par.push(move || slot.set(walk_pass(device, checked, build, "lamp", &lamp_text(), walked, first_cross, parked)));
            }
            if has_walk_later {
                let slot = &walk_later_slot;
                par.push(move || slot.set(walk_passes(device, checked, build, walked, later_cross, false, None, false)));
            }
            if has_sheets_later {
                let st = sheet_texts.as_ref().unwrap().marching(later_cross);
                let slot = &sheets_later_slot;
                par.push(move || slot.set(sheets_pass(device, checked, build, Some(st))));
            }
            if has_lean_sheets {
                let st = lean.unwrap();
                let slot = &lean_sheets_slot;
                par.push(move || slot.set(sheets_pass(device, checked, build, st)));
            }
            if let Some((_, specs, normal_texts)) = &formula_spec {
                if shared_interp_march {
                    let t = interp.unwrap();
                    let slot = &formula_shared_march_slot;
                    par.push(move || {
                        let text = frame::lit_formula_march_with(build, t, Cross::Sampling, 0);
                        let mb = with_spill_binding(geo_bindings(vec![0, 2, 4, 5, 7, 20, 40, 41, 42, 49, 50, 52], build.geo_hi), &text);
                        let nb = with_spill_binding(geo_bindings(vec![0, 2, 4, 5, 7, 20, 21, 40, 41, 49, 50, 52], build.geo_hi), &text);
                        let mut made = frame::pipelines(device, &["fmarch", "fnormal"], &text, checked, None, true).into_iter();
                        let march = Pass { pipeline: made.next().expect("fmarch"), bindings: mb, group: Default::default(), listed: None };
                        let normal = Pass { pipeline: made.next().expect("fnormal"), bindings: nb, group: Default::default(), listed: None };
                        slot.set((Marches { stage: (Cross::Sampling, 0), passes: vec![march], bin: None }, normal));
                    });
                } else {
                    for ((st, list, bins, kept), slot) in specs.iter().zip(&formula_marches_slots) {
                        let st = *st;
                        let kept = *kept;
                        par.push(move || slot.set(formula_marches(device, checked, build, list, st, bins.as_ref(), kept)));
                    }
                    let slot = &formula_normals_slot;
                    par.push(move || {
                        let normals = match (interp, normal_texts) {
                            (Some(t), _) => vec![formula_normal(device, checked, build, t, true)],
                            (None, Some(list)) => list.iter().map(|t| formula_normal(device, checked, build, t, false)).collect(),
                            (None, None) => Vec::new(),
                        };
                        slot.set(normals);
                    });
                }
                {
                    let slot = &formula_settle_slot;
                    par.push(move || {
                        let settle = match interp {
                            Some(_) => formula_settle(device, checked, build, crate::interp::wgsl(crate::interp::Text::default()), true),
                            None => {
                                let m = s.moving.as_ref().unwrap();
                                let none = m.wgsl_group(&shapes::Group::default());
                                formula_settle(device, checked, build, &none, false)
                            }
                        };
                        slot.set(settle);
                    });
                }
                {
                    let slot = &formula_plan_slot;
                    par.push(move || {
                        // All 7 tiny planning/leaving helpers share one ShaderModule instead of parsing 7 copies.
                        let plan_text = frame::lit_parked_with(build, "");
                        let leave_b = vec![0u32, 21, 40, 41, 42, 49, 50, 52];
                        let entries = ["fplan_march", "fplan_proof", "fplan_walk", "fleave_eye", "fleave_lamp", "fplan_bin", "fplan_groups"];
                        let bindings = [vec![52, 54], vec![49, 52, 54], vec![49, 52, 54], leave_b.clone(), leave_b, vec![52, 54], vec![52, 54]];
                        let made: Vec<Pass> = frame::pipelines(device, &entries, &plan_text, checked, None, true)
                            .into_iter()
                            .zip(bindings)
                            .map(|(pipeline, bindings)| Pass { pipeline, bindings, group: Default::default(), listed: None })
                            .collect();
                        slot.set(made);
                    });
                }
            }
            {
                let b0 = shade_bindings.clone();
                let paints_ref = paints.as_deref();
                let has_studio = studio.is_some();
                let s0 = &shade0_slot;
                par.push(move || {
                    s0.set(make_pass(device, checked, build, "shade", &frame::shade_text_for(false, grained, has_studio), b0, paints_ref, shade_march));
                });
                let b1 = shade_bindings;
                let s1 = &shade1_slot;
                par.push(move || {
                    s1.set(make_pass(device, checked, build, "shade", &frame::shade_text_for(true, grained, has_studio), b1, paints_ref, shade_march));
                });
            }
            if studio.is_some() {
                let slot = &ground_shade_slot;
                par.push(move || slot.set(ground::GroundShade::new(device, queue)));
            }
            {
                let slot = &pre_slot;
                par.push(move || slot.set(pre::Pre::new(device, checked)));
            }
            {
                let slot = &plan_sheets_slot;
                par.push(move || slot.set(pipeline_pass(device, checked, "plan_sheets", frame::PLAN_SHEETS.into(), vec![42, 54])));
            }
            par.run(device)?;
        }

        let sheets_cell = std::cell::OnceCell::new();
        if !defer_sheets {
            let _ = sheets_cell.set(walk_sheets_slot.take());
        }
        let mut walk = vec![(
            first_cross,
            Walk { eye: walk_eye_slot.take(), sheets: sheets_cell, lamp: walk_lamp_slot.take(), moving_eye: moving_eye_lazy(build, walked, first_cross, parked) },
        )];
        if has_walk_later {
            walk.push((later_cross, walk_later_slot.take()));
        }
        let mut sheets = Vec::new();
        if has_sheets_later {
            sheets.push((later_cross, sheets_later_slot.take()));
        }
        let lean_sheets = has_lean_sheets.then(|| lean_sheets_slot.take());
        let plan_sheets = plan_sheets_slot.take();
        let formula = formula_spec.map(|(texts, _, _)| {
            let again = [formula_eye_again_slot.take(), formula_lamp_again_slot.take()];
            let mut helpers = formula_plan_slot.take().into_iter();
            let settle = formula_settle_slot.take();
            let plan = [
                helpers.next().expect("fplan_march"),
                helpers.next().expect("fplan_proof"),
                helpers.next().expect("fplan_walk"),
                helpers.next().expect("fleave_eye"),
                helpers.next().expect("fleave_lamp"),
                // (The settling's size: `fplan_march`'s and `fplan_groups`' to write.)
                settle,
                helpers.next().expect("fplan_bin"),
                helpers.next().expect("fplan_groups"),
            ];
            let (marches, normals) = if shared_interp_march {
                let (m, n) = formula_shared_march_slot.take();
                (vec![m], vec![n])
            } else {
                (formula_marches_slots.into_iter().map(Slot::take).collect(), formula_normals_slot.take())
            };
            Formula { again, plan, marches, normals, rounds: formula_rounds(), texts }
        });
        let ao: Vec<Pass> = ao_slots.into_iter().map(Slot::take).collect();
        let shade = [shade0_slot.take(), shade1_slot.take()];
        let ground = studio.as_ref().map(|_| (ground_shade_slot.take(), ground_cast_slot.take()));
        let pre = pre_slot.take();
        let tiny = |label: &str| empty(label, 16, U::STORAGE);
        let spill_slots = if interp.is_some() { s.interp_text.slots.max(s.interp_text.slope_slots) } else { 0 };
        let (fspill, spill_wg) = if spill_slots > 0 {
            const SPILL_BUDGET_BYTES: u64 = 32 << 20;
            let wg = (SPILL_BUDGET_BYTES / (256 * spill_slots as u64)).clamp(1, 256) as u32;
            let bytes = wg as u64 * 64 * spill_slots as u64 * 4;
            fits(device, "the interpreter's spill buffer", bytes, true)?;
            (empty("the interpreter's spill buffer", bytes, U::STORAGE), wg)
        } else {
            (tiny("the interpreter's spill buffer"), 0)
        };
        let fargs = empty("the formula pass's dispatches", frame::FORMULA_ARGS_BYTES, U::STORAGE | U::INDIRECT | U::COPY_DST);
        // Keep one piece per box in stage-0 native formula marches so adaptive
        // banding and retry lists never move sample boundaries along a ray.
        queue.write_buffer(&fargs, frame::F_WALK_ARGS + 12, bytemuck::bytes_of(&1u32));
        if spill_wg > 0 {
            queue.write_buffer(&fargs, frame::F_MARCH_ARGS + 12, bytemuck::bytes_of(&spill_wg));
            queue.write_buffer(&fargs, frame::F_SETTLE_ARGS + 12, bytemuck::bytes_of(&spill_wg));
            let sheets_cap = if has_sheet_formulas { spill_wg } else { 0 };
            queue.write_buffer(&fargs, frame::F_SHEETS_ARGS + 12, bytemuck::bytes_of(&sheets_cap));
            queue.write_buffer(&fargs, frame::F_PAINT_ARGS + 12, bytemuck::bytes_of(&spill_wg));
        }
        let mut p = Passes {
            device: device.clone(),
            cam: empty("cam", size_of::<Cam>() as u64, U::UNIFORM | U::COPY_DST),
            light: empty("lit", size_of::<Lit>() as u64, U::UNIFORM | U::COPY_DST),
            tables: tables_buf,
            geo,
            geo_hi,
            geo_hi_view,
            geo_hi_bytes,
            moment_pad_lo,
            moment_pad_hi,
            lay,
            layout,
            inst,
            eye_update: None,
            gbuf: tiny("what each pixel sees"),
            veil: tiny("clear walls and ghosts in front"),
            image: tiny("picture and resting sum"),
            round,
            todo: tiny("the pixels to draw again"),
            left,
            walk,
            sheets,
            sheet_texts,
            lean_sheets,
            split,
            fill: fill_lazy(),
            coarse: std::cell::Cell::new(0),
            rounds: Default::default(),
            clear: tables.clear_instances > 0,
            ghosts: std::cell::Cell::new(false),
            film: std::cell::Cell::new(false),
            sheet_formulas: std::cell::Cell::new(has_sheet_formulas),
            from_formulas,
            sheets_fast,
            lamp_fast,
            plan_sheets,
            model_eye: std::cell::Cell::new(None),
            moving: std::cell::Cell::new(false),
            formula,
            flay,
            fmem: tiny("the formula pass's memory"),
            fspill,
            spill_wg,
            fatom: empty("the formula pass's atomics", frame::FORMULA_CTL_BYTES, U::STORAGE | U::COPY_SRC | U::COPY_DST),
            fargs,
            parity: std::cell::Cell::new(0),
            round_flags: std::cell::Cell::new(0),
            lod_rad: std::cell::Cell::new(0.0),
            has_formulas,
            changing: inline_wgsl,
            build,
            march_now,
            wanted: None,
            prep: None,
            prep_failed,
            notes,
            speed: None,
            workers: Workers::default(),
            first: std::cell::Cell::new(false),
            shade,
            studio,
            ground,
            ao,
            unsure,
            pre: std::cell::RefCell::new(pre),
            interp: paint_interp.is_some(),
            room: 0,
            peak_pixels: 0,
            checked,
            roots: tables.roots,
            robot_bytes: 0,
        };
        p.make_room(device, queue, pixels)?;
        p.count_bytes();
        Ok(p)
    }

    pub fn frame_bytes(&self, pixels: u64) -> u64 {
        pixels * (GBUF_BYTES + VEIL_BYTES + IMAGE_BYTES + SUM_BYTES + 4 + pre::SEED_BYTES) + left_words(pixels, self.split.is_some()) * 4
    }

    fn buffers(&self) -> impl Iterator<Item = &wgpu::Buffer> {
        [
            &self.cam,
            &self.light,
            &self.tables,
            &self.geo,
            &self.lay,
            &self.inst,
            &self.gbuf,
            &self.veil,
            &self.image,
            &self.round,
            &self.todo,
            &self.left,
            &self.flay,
            &self.fmem,
            &self.fspill,
            &self.fatom,
            &self.fargs,
        ]
        .into_iter()
        .chain(self.eye_update.iter().map(|e| &e.origins))
    }

    pub(super) fn count_bytes(&mut self) {
        let studio_bytes = self.studio.as_ref().map_or(0, |s| s.bytes) + self.ground.as_ref().map_or(0, |g| g.0.bytes);
        // (The guesses texture is made as large as the pictures drawn: counted as the room's.)
        let seeds = self.pre.borrow().bytes() + self.room * pre::SEED_BYTES;
        let all: u64 = self.buffers().map(wgpu::Buffer::size).sum::<u64>() + self.geo_hi_bytes + studio_bytes + seeds;
        self.robot_bytes = all.saturating_sub(self.frame_bytes(self.room));
    }

    pub fn set_studio(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, preset: studio::StudioPreset) {
        if let Some(s) = &mut self.studio {
            if s.preset != preset {
                s.rebuild(device, queue, preset);
            }
            if self.layout.spare0 != preset.id() {
                self.layout.spare0 = preset.id();
                queue.write_buffer(&self.lay, 0, bytemuck::bytes_of(&self.layout));
            }
        }
    }

    pub fn studio_preset(&self) -> Option<studio::StudioPreset> {
        self.studio.as_ref().map(|s| s.preset)
    }

    pub fn make_room(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, pixels: u64) -> Result<bool, String> {
        self.reserve(device, queue, pixels, pixels.max(self.room))
    }

    /// A window drag can add a few pixels every frame. Leave a little room to grow,
    /// but never require a larger binding than the picture itself needs. Give back
    /// a large window's buffers once the area falls to a quarter.
    pub(crate) fn resize(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, pixels: u64) -> Result<bool, String> {
        if pixels <= self.room / 4 {
            // If there isn't room for both sets, the existing buffers still fit.
            return Ok(self.reserve(device, queue, pixels, pixels).unwrap_or(false));
        }
        let capacity = super::grow(self.room, pixels);
        self.reserve(device, queue, pixels, capacity).or_else(|err| if capacity > pixels { self.make_room(device, queue, pixels) } else { Err(err) })
    }

    fn reserve(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, pixels: u64, room: u64) -> Result<bool, String> {
        // Keep temporal guesses independent of spare capacity. A new peak always
        // starts cold. After a shrink or regrowth the last picture still seeds the next.
        let changed = room != self.room;
        if changed {
            let old = (pixels <= self.peak_pixels).then(|| self.gbuf.clone());
            self.allocate(device, queue, room, pixels.max(self.peak_pixels))?;
            self.pre.get_mut().old_hits = old;
        } else if self.formula.is_some() && self.peak_pixels < FORMULA_CARRIED && pixels > self.peak_pixels {
            let cap = pixels.min(FORMULA_CARRIED) as u32;
            queue.write_buffer(&self.flay, std::mem::offset_of!(frame::FLay, carry_cap) as u64, bytemuck::bytes_of(&cap));
        }
        if pixels > self.peak_pixels {
            self.peak_pixels = pixels;
            self.pre.get_mut().forget();
        }
        Ok(changed)
    }

    fn allocate(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, pixels: u64, peak: u64) -> Result<(), String> {
        if pixels.checked_mul(GBUF_BYTES.max(VEIL_BYTES)).is_none() {
            return Err(format!("{pixels} pixels exceed max_buffer_size"));
        }
        fits(device, "what each pixel of a picture sees", pixels * GBUF_BYTES, true)?;
        fits(device, "the clear walls and ghosts in front of each pixel of a picture", pixels * VEIL_BYTES, true)?;
        fits(device, "picture and resting sum", pixels * (IMAGE_BYTES + SUM_BYTES), true)?;
        let (slots, pool) = (pixels.min(FORMULA_SLOTS), formula_pool());
        // Keep the pool's thresholds for park_offer and park_begin unchanged. Even when
        // they let every pixel take its largest block, only this many boxes are reachable.
        let boxes = pool.min(slots * BOXES_PER_SLOT);
        let job_words = slots * (size_of::<frame::FormulaJob>() as u64 / 4);
        // One piece per box (F_WALK_ARGS above), hence at most one proof request each.
        let list_words = 3 * slots + 2 * (pool / 4).max(1 << 18).min(boxes);
        // As before, half the peak can carry work into the next round. A smaller
        // picture never needs to carry more than every pixel, even after a shrink.
        let carry_cap = peak.min(FORMULA_CARRIED).min(2 * pixels);
        let carry_words = carry_cap.max(pixels.min(FORMULA_CARRIED)) * 8;
        let box_words = boxes * frame::FORMULA_BOX_WORDS;
        // (And fbin: a word a box, lit/formula_walk.wgsl `fbin_scatter`.)
        let fmem_bytes = (job_words + list_words + carry_words + box_words + boxes) * 4;
        let fatom_bytes = frame::FORMULA_CTL_BYTES + boxes * frame::FORMULA_RES_WORDS * 4;
        if self.formula.is_some() {
            fits(device, "the formula pass's memory", fmem_bytes, true)?;
            fits(device, "the formula pass's atomics", fatom_bytes, true)?;
        }
        let empty = |label: &str, size: u64| {
            device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size, usage: U::STORAGE | U::COPY_SRC | U::COPY_DST, mapped_at_creation: false })
        };
        // Keep the old bindings intact until the driver accepts the whole allocation.
        let scratch = |old: &wgpu::Buffer, label, size| {
            if self.formula.is_some() && old.size() != size { empty(label, size) } else { old.clone() }
        };
        [self.gbuf, self.veil, self.image, self.todo, self.left, self.fmem, self.fatom] = crate::readback::gpu_errors(device, || {
            Ok([
                empty("what each pixel sees", pixels * GBUF_BYTES),
                empty("clear walls and ghosts in front", pixels * VEIL_BYTES),
                empty("picture and resting sum", pixels * (IMAGE_BYTES + SUM_BYTES)),
                empty("the pixels to draw again", pixels * 4),
                empty("the pixels left unfinished", LEFT_BYTES + left_words(pixels, self.split.is_some()) * 4),
                scratch(&self.fmem, "the formula pass's memory", fmem_bytes),
                scratch(&self.fatom, "the formula pass's atomics", fatom_bytes),
            ])
        })?;
        if self.formula.is_some() {
            let flay = frame::FLay {
                cap: slots as u32,
                carry_cap: carry_cap as u32,
                box_cap: pool as u32,
                job_at: 0,
                list_at: job_words as u32,
                carry_at: (job_words + list_words) as u32,
                box_at: (job_words + list_words + carry_words) as u32,
                bin_at: (job_words + list_words + carry_words + box_words) as u32,
            };
            queue.write_buffer(&self.flay, 0, bytemuck::bytes_of(&flay));
        }
        self.layout.sum_at = pixels as u32;
        queue.write_buffer(&self.lay, 0, bytemuck::bytes_of(&self.layout));
        if pixels < self.room {
            self.pre.get_mut().shrink(pixels);
        }
        self.room = pixels;
        self.count_bytes();
        self.rebind(device);
        Ok(())
    }

    /// Every compiled pass, including any lazily compiled listed-sheets retry entry.
    fn passes(&self) -> impl Iterator<Item = &Pass> {
        let formula =
            self.formula.iter().flat_map(|f| f.again.iter().chain(&f.plan).chain(f.marches.iter().flat_map(|m| m.passes.iter().chain(m.bin.iter().flatten()))).chain(&f.normals));
        let fast = self
            .lean_sheets
            .iter()
            .chain(self.sheets_fast.as_ref().and_then(LazyPass::get))
            .chain(self.split.iter().flat_map(|s| s.all(true)).filter_map(LazyPass::get))
            .chain(self.fill.iter().filter_map(LazyPass::get))
            .chain(self.lamp_fast.get())
            .chain(std::iter::once(&self.plan_sheets))
            .chain(self.ground.as_ref().map(|g| &g.1));
        let all = self
            .shade
            .iter()
            .chain(&self.ao)
            .chain(self.unsure.get())
            .chain(self.walk.iter().flat_map(|(_, w)| w.eager_passes()))
            .chain(self.sheets.iter().map(|(_, p)| p))
            .chain(formula)
            .chain(fast);
        all.flat_map(|p| std::iter::once(p).chain(p.listed.as_ref().and_then(LazyPass::get)))
    }

    pub(super) fn bind(&mut self, device: &wgpu::Device) {
        self.pre.get_mut().forget();
        self.rebind(device);
    }

    fn rebind(&mut self, device: &wgpu::Device) {
        self.pre.get_mut().bind(&self.cam, &self.gbuf);
        let pre = self.pre.borrow();
        for p in self.passes() {
            *p.group.borrow_mut() = Some(self.group(device, &pre, &p.pipeline, &p.bindings));
        }
    }

    pub(super) fn group(&self, device: &wgpu::Device, pre: &pre::Pre, pipeline: &wgpu::ComputePipeline, bindings: &[u32]) -> wgpu::BindGroup {
        let entries: Vec<_> = bindings
            .iter()
            .map(|&b| {
                let resource = if pre::EYE_BINDINGS.contains(&b) { wgpu::BindingResource::TextureView(pre.view()) } else { self.resource(b) };
                wgpu::BindGroupEntry { binding: b, resource }
            })
            .collect();
        device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &pipeline.get_bind_group_layout(0), entries: &entries })
    }

    /// The passes that read the guesses texture (`pre::EYE_BINDINGS`), bound to it again.
    pub(super) fn bind_seeds(&self, device: &wgpu::Device, pre: &pre::Pre) {
        let extra = self.lamp_fast.get().filter(|p| p.bindings.iter().any(|b| pre::EYE_BINDINGS.contains(b)));
        for p in self.walk.iter().flat_map(|(_, w)| std::iter::once(&w.eye).chain(w.moving_eye.get())).chain(extra) {
            *p.group.borrow_mut() = Some(self.group(device, pre, &p.pipeline, &p.bindings));
        }
    }

    fn resource(&self, binding: u32) -> wgpu::BindingResource<'_> {
        match binding {
            5 => wgpu::BindingResource::TextureView(&self.geo_hi_view),
            28 => wgpu::BindingResource::TextureView(&self.studio.as_ref().expect("studio IBL view").view),
            29 => wgpu::BindingResource::Sampler(&self.studio.as_ref().expect("studio IBL sampler").sampler),
            30 | 31 => wgpu::BindingResource::TextureView(&self.ground.as_ref().expect("the floor's map").0.map_view),
            33 => self.ground.as_ref().expect("the floor's map").0.place_buf.as_entire_binding(),
            34 => self.ground.as_ref().expect("the floor's map").0.hits.as_entire_binding(),
            _ => self.buffer(binding).as_entire_binding(),
        }
    }

    fn buffer(&self, binding: u32) -> &wgpu::Buffer {
        match binding {
            0 => &self.cam,
            1 => &self.tables,
            2 => &self.inst,
            4 => &self.geo,
            7 => &self.lay,
            20 => &self.light,
            21 => &self.gbuf,
            25 => &self.veil,
            26 => &self.image,
            40 => &self.round,
            41 => &self.todo,
            42 => &self.left,
            49 => &self.flay,
            50 => &self.fmem,
            51 => &self.fspill,
            52 => &self.fatom,
            54 => &self.fargs,
            _ => unreachable!("unexpected binding {binding}"),
        }
    }

    /// The trees shown, with the bodies in them moved.
    pub(crate) fn show_moved(&mut self, queue: &wgpu::Queue, trees: &[crate::scene::TNode]) {
        self.model_eye.set(None);
        queue.write_buffer(&self.tables, 0, bytemuck::cast_slice(trees));
        self.pre.get_mut().show();
    }

    pub fn show(&mut self, queue: &wgpu::Queue, trees: &[crate::scene::TNode], irec: &[[u32; 4]], roots: [u32; 2]) {
        self.model_eye.set(None);
        assert!(size_of_val(trees) as u64 <= self.layout.irec as u64 * 4, "the trees shown fit the room made for them");
        if !trees.is_empty() {
            queue.write_buffer(&self.tables, 0, bytemuck::cast_slice(trees));
        }
        self.set_irec(queue, irec);
        self.roots = roots;
        // (No guesses from the trees before.)
        self.pre.get_mut().show();
    }

    pub(crate) fn set_irec(&self, queue: &wgpu::Queue, irec: &[[u32; 4]]) {
        queue.write_buffer(&self.tables, self.layout.irec as u64 * 4, bytemuck::cast_slice(irec));
        self.ghosts.set(irec.iter().any(|r| r[0] & crate::viewer::draw::GHOSTED != 0));
        let now = sheet_formulas(&self.from_formulas, irec);
        if self.sheet_formulas.replace(now) != now && self.spill_wg > 0 {
            let cap = if now { self.spill_wg } else { 0 };
            queue.write_buffer(&self.fargs, frame::F_SHEETS_ARGS + 12, bytemuck::bytes_of(&cap));
        }
    }

    pub(crate) fn set_looks_at(&self, queue: &wgpu::Queue, first: usize, looks: &[[f32; 8]]) {
        if !looks.is_empty() {
            let offset = self.layout.looks as u64 * 4 + (first * size_of::<[f32; 8]>()) as u64;
            queue.write_buffer(&self.tables, offset, bytemuck::cast_slice(looks));
        }
    }

    pub(super) fn write_moment(&self, queue: &wgpu::Queue, start: usize, moment: &[u32]) {
        let split = self.layout.geo_split as usize;
        let end = start + moment.len();
        if start < split {
            let lo_len = end.min(split) - start;
            queue.write_buffer(&self.geo, start as u64 * 4, bytemuck::cast_slice(&moment[..lo_len]));
        }
        if end > split {
            let hi_start = start.max(split) - split;
            let hi_end = end - split;
            let t0 = hi_start / 4;
            let t1 = hi_end.div_ceil(4);
            let align_start = t0 * 4 + split;
            let w = frame::GEO_TEX_WIDTH as usize;
            let layer_texels = w * frame::GEO_TEX_HEIGHT as usize;
            let mut cur = t0;
            while cur < t1 {
                let layer = cur / layer_texels;
                let rem = cur % layer_texels;
                let y = rem / w;
                let x = rem % w;
                let row_end = (cur + (w - x)).min(t1);
                let count = row_end - cur;
                let mut texels = vec![0u32; count * 4];
                for (i, texel) in texels.iter_mut().enumerate() {
                    let gidx = split + cur * 4 + i;
                    *texel = if gidx >= start && gidx < end {
                        moment[gidx - start]
                    } else if gidx < start && gidx >= align_start && gidx - align_start < 3 {
                        self.moment_pad_lo[gidx - align_start]
                    } else if gidx >= end && gidx - end < 3 {
                        self.moment_pad_hi[gidx - end]
                    } else {
                        0
                    };
                }
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &self.geo_hi,
                        mip_level: 0,
                        origin: wgpu::Origin3d { x: x as u32, y: y as u32, z: layer as u32 },
                        aspect: wgpu::TextureAspect::All,
                    },
                    bytemuck::cast_slice(&texels),
                    wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(count as u32 * 16), rows_per_image: Some(1) },
                    wgpu::Extent3d { width: count as u32, height: 1, depth_or_array_layers: 1 },
                );
                cur = row_end;
            }
        }
    }
}
