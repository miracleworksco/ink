pub fn cut(text: &str, on: &[&str]) -> String {
    let mut src = String::with_capacity(text.len());
    for line in text.lines() {
        let mut l = line;
        while let Some(rest) = on.iter().find_map(|m| l.strip_prefix(m)) {
            l = rest.strip_prefix(' ').filter(|r| r.starts_with("//")).unwrap_or(rest);
        }
        src.push_str(l);
        src.push('\n');
    }
    src
}

#[derive(Clone, Copy, Default)]
pub struct Switches {
    pub stats: bool,
    pub entry: bool,
    pub fused: bool,
    pub changing: bool,
    pub parked: bool,
    pub geo_hi: bool,
    pub unbounded: bool,
    /// The floor's map keeps what its rays met of the bodies that never move (lit/ground.wgsl).
    pub ground_cache: bool,
    pub no_normal: bool,
    /// The eye's passes (`fn eye(`): a box's hit notes where its normal is to be had, and the walk's
    /// end gives the one hit that stands it (shader.wgsl `finish_normal`), not each box hit on the way.
    pub defer_normal: bool,
    pub eye_ray: bool,
    pub seam_walls: bool,
    pub no_cap: bool,
    pub ops_reg64: bool,
    /// A moving picture's rays in singles alone (shader.wgsl `FAST_F32`): no pairs, so a far eye's
    /// boxes are met only to the rounding of large numbers. Never a resting picture's.
    pub fast_f32: bool,
    /// A pass never given a proxy's size (common.wgsl `USE_LOD`): its walk without the proxies.
    pub no_lod: bool,
    /// No clear body's look is dull (sheets.wgsl `CLEAR_DULL`): each is clear enough to see through.
    pub no_dull: bool,
    /// Threads per workgroup for `begin_group`/`end_group` (`GROUP_SIZE`, 64 when 0).
    pub group_size: u32,
}

/// What a scene's passes are all compiled for: the GPU's fused multiply-add (`//F:`), geometry past
/// bank 0 (`//H:`), boolean DAGs in 64 registers (`OPS_REG64`, lit/mod.rs `build_ops_reg64`), and a
/// moving picture's singles (`FAST_F32`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Build {
    pub fused: bool,
    pub geo_hi: bool,
    pub ops_reg64: bool,
    pub fast_f32: bool,
}

impl Build {
    pub fn new(fused: bool, geo_hi: bool) -> Build {
        Build { fused, geo_hi, ..Default::default() }
    }

    /// The same for a moving picture's pass.
    pub fn moving(self) -> Build {
        Build { fast_f32: true, ..self }
    }
}

/// Room for a walk's way back up a body's tree of blocks (shader.wgsl
/// `instance`'s `ns`): its depth's (at most 7, scene.rs), and one to spare.
pub const BRICK_DEPTH: u32 = 8;

pub fn first_hit(s: &Switches) -> String {
    walk_text(s, false)
}

fn walk_text(s: &Switches, ground: bool) -> String {
    // Eye and clear-wall rays, and rays that need no normals (lamp, AO, ground),
    // have one stack column per lane. An inline interpreter needs that memory itself.
    let shared = !s.entry && !s.changing && (s.eye_ray || s.no_normal);
    let mut src = format!(
        "const MAXSTEPS: u32 = 4096u;\nconst TREE_STACK: u32 = {}u;\nconst BRICK_DEPTH: u32 = {}u;\nconst SLICE: f32 = 1.0;\nconst SLICE_GROW: f32 = 8.0;\nconst SLICES: u32 = 3u;\nconst BY_AXIS: bool = false;\nconst BOUNDED: bool = {};\nconst NEED_NORMAL: bool = {};\nconst DEFER_NORMAL: bool = {};\nconst EYE_RAY: bool = {};\nconst SEAM_WALLS: bool = {};\nconst CAN_CAP: bool = {};\nconst OPS_REG64: bool = {};\nconst FAST_F32: bool = {};\nconst SHEETS_FACES: u32 = {}u;\nconst SHEETS_KEEP: u32 = {}u;\nconst USE_LOD: bool = {};\nconst CLEAR_DULL: bool = {};\nconst GROUP_SIZE: u32 = {}u;\nconst STACK_SHARED: bool = {};\nconst STACK_WORDS: u32 = select(1u, TREE_STACK * GROUP_SIZE, STACK_SHARED);\n",
        crate::scene::TLAS_DEPTH,
        BRICK_DEPTH,
        !s.unbounded,
        !s.no_normal,
        s.defer_normal,
        s.eye_ray,
        s.seam_walls,
        !s.no_cap,
        s.ops_reg64,
        s.fast_f32,
        SHEETS_FACES,
        SHEETS_KEEP,
        !s.no_lod,
        !s.no_dull,
        if s.group_size == 0 { 64 } else { s.group_size },
        shared,
    );
    let on: Vec<&str> = [
        (s.stats, "//S:"),
        (s.entry, "//E:"),
        (s.fused, "//F:"),
        (!s.fused, "//D:"),
        (s.geo_hi, "//H:"),
        (s.changing, "//K:"),
        (s.parked, "//Q:"),
        (ground, "//GROUND:"),
        (s.ground_cache, "//CACHE:"),
        (s.ground_cache, "//COARSE:"),
    ]
    .into_iter()
    .filter(|w| w.0)
    .map(|w| w.1)
    .collect();
    src += &cut(include_str!("shader.wgsl"), &on);
    src
}

pub fn lit(fused: bool, own: &str) -> String {
    lit_changing(fused, own, None)
}

pub fn compiled(changing: &str) -> String {
    compiled_for(changing, crate::shapes::Cross::Proof)
}

pub fn compiled_for(changing: &str, march: crate::shapes::Cross) -> String {
    changing.to_string() + &crate::shapes::cross_wgsl_for(march)
}

pub fn lit_changing(fused: bool, own: &str, changing: Option<&str>) -> String {
    lit_changing_for(fused, own, changing, crate::shapes::Cross::Proof)
}

pub fn lit_changing_for(fused: bool, own: &str, changing: Option<&str>, march: crate::shapes::Cross) -> String {
    lit_changing_for_hi(fused, false, own, changing, march)
}

pub fn lit_changing_for_hi(fused: bool, geo_hi: bool, own: &str, changing: Option<&str>, march: crate::shapes::Cross) -> String {
    lit_changing_with(Build::new(fused, geo_hi), own, changing, march)
}

pub fn lit_changing_with(b: Build, own: &str, changing: Option<&str>, march: crate::shapes::Cross) -> String {
    lit_text(b, false, own, changing, march, changing.is_some(), 64)
}

// Native AO and shade only evaluate scalar programs. A half tile needs half
// the interpreter's workgroup registers. Slope evaluation still needs 64 columns.
pub(crate) const PIXEL_LANES: u32 = 32;

pub(crate) fn lit_pixels(b: Build, own: &str, changing: Option<&str>, march: crate::shapes::Cross) -> String {
    lit_text(b, false, own, changing, march, changing.is_some(), PIXEL_LANES)
}

/// The faces the clear walls walk a body for, and keep (sheets.wgsl), moving and at rest alike: a
/// moving picture that kept fewer showed fewer layers of glass than the picture it stopped on (see
/// sheets.wgsl). web/src/shaders.ts mirrors them.
pub const SHEETS_FACES: u32 = 32;
pub const SHEETS_KEEP: u32 = 16;

/// A moving picture's pass (`//M:`): a ray a 2x2 quad (lamp.wgsl `lamp_half`, ao.wgsl `ao_half`), or the
/// clear walls' at every pixel (sheets.wgsl), in singles.
pub fn lit_moving_hi(fused: bool, geo_hi: bool, own: &str, changing: Option<&str>, march: crate::shapes::Cross) -> String {
    lit_moving_with(Build::new(fused, geo_hi), own, changing, march)
}

/// The same, in a moving picture's singles (`FAST_F32`) whatever `b` says.
pub fn lit_moving_with(b: Build, own: &str, changing: Option<&str>, march: crate::shapes::Cross) -> String {
    lit_text(b.moving(), true, own, changing, march, changing.is_some(), 64)
}

/// lit/common.wgsl `ROUND_FILM`.
pub(crate) const ROUND_FILM: u32 = 0x0800_0000;

/// What a clear walls' pass draws of the pixels whose ray meets a box a formula draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SheetsOf {
    /// All of them, face by face with the formulas where it `marches`.
    Every,
    /// None: it leaves them (`//Y:`, `//L:`) and draws the rest as fitted, or a moving picture's ghosts' boxes as a film.
    Fitted,
    /// Those alone (`sheets_left`, `//XL:`), a body swept as fitted till its first such box; and a later round's (`sheets`).
    Left,
}

/// The clear walls' pass (lit/sheets.wgsl), a moving picture's (in singles, `b` whatever) or a resting
/// one's. `marches`: some clear or ghosted body is drawn from formulas `changing` marches (`//X:`);
/// else `changing` is at most a clear part's paint, and no body is walked a face at a time.
pub fn lit_sheets(b: Build, moving: bool, changing: Option<&str>, march: crate::shapes::Cross, marches: bool, of: SheetsOf) -> String {
    let marks: &[&str] = match of {
        SheetsOf::Every => &[],
        SheetsOf::Fitted => &["//Y:", "//L:"],
        SheetsOf::Left => &["//L:", "//XL:", "//XS:"],
    };
    lit_text(if moving { b.moving() } else { b }, moving, &cut(SHEETS, marks), changing, march, marches && changing.is_some(), 64)
}

/// Between the eye's pass and the clear walls': the tiles to draw (lit/plan_sheets.wgsl).
pub const PLAN_SHEETS: &str = include_str!("lit/plan_sheets.wgsl");
/// A moving picture's clear walls traced a pixel in each block, given to the rest.
pub const VEIL_FILL: &str = include_str!("lit/veil_fill.wgsl");
const SHEETS: &str = include_str!("lit/sheets.wgsl");

fn lit_text(b: Build, moving: bool, own: &str, changing: Option<&str>, march: crate::shapes::Cross, marches: bool, lanes: u32) -> String {
    // (`//M:`: a moving picture's lines. `//X:`: the clear walls' walk a face at a time, for formulas.)
    let marks: Vec<&str> =
        [(true, "//N:"), (changing.is_some(), "//K:"), (moving, "//M:"), (marches, "//X:"), (!marches, "//NX:")].into_iter().filter(|m| m.0).map(|m| m.1).collect();
    let is_sheets = own.contains("fn sheets(");
    let is_lamp = own.contains("fn lamp(");
    let no_normal = is_lamp || own.contains("fn ao(");
    let is_eye = own.contains("fn eye(");
    first_hit(&Switches {
        fused: b.fused,
        changing: changing.is_some(),
        geo_hi: b.geo_hi,
        no_normal,
        defer_normal: is_eye,
        eye_ray: is_eye || is_sheets,
        seam_walls: is_sheets,
        no_cap: is_lamp || is_sheets,
        ops_reg64: b.ops_reg64,
        fast_f32: b.fast_f32,
        // (The clear walls' walk is never given a proxy's size.)
        no_lod: is_sheets,
        group_size: if is_sheets && marches { 16 } else { lanes },
        ..Default::default()
    }) + LIT_COMMON
        + &cut(own, &marks)
        + &changing.map(|c| compiled_for(c, march)).unwrap_or_default()
}

pub fn lit_parked(fused: bool, own: &str) -> String {
    lit_parked_hi(fused, false, own)
}

pub fn lit_parked_hi(fused: bool, geo_hi: bool, own: &str) -> String {
    lit_parked_with(Build::new(fused, geo_hi), own)
}

pub fn lit_parked_with(b: Build, own: &str) -> String {
    let is_lamp = own.contains("fn lamp(");
    let eye_ray = own.contains("fn eye(");
    first_hit(&Switches {
        fused: b.fused,
        parked: true,
        geo_hi: b.geo_hi,
        no_normal: is_lamp,
        defer_normal: eye_ray,
        eye_ray,
        no_cap: is_lamp,
        ops_reg64: b.ops_reg64,
        fast_f32: b.fast_f32,
        ..Default::default()
    }) + LIT_COMMON
        + &cut(FORMULA_WALK, &["//Q:"])
        + &cut(own, &["//Q:"])
}

/// A moving picture's lamp pass (`lamp_half`), parked so parts drawn from their formula stay
/// shadowed while moving (`//M:`, `//QM:`, `FAST_F32`).
pub fn lit_moving_parked_with(b: Build, own: &str) -> String {
    let b = b.moving();
    first_hit(&Switches { fused: b.fused, parked: true, geo_hi: b.geo_hi, no_normal: true, no_cap: true, ops_reg64: b.ops_reg64, fast_f32: b.fast_f32, ..Default::default() })
        + LIT_COMMON
        + &cut(FORMULA_WALK, &["//Q:"])
        + &cut(own, &["//Q:", "//M:", "//QM:"])
}

pub fn lit_formula_march(fused: bool, changing: &str, march: crate::shapes::Cross, stage: u32) -> String {
    lit_formula_march_hi(fused, false, changing, march, stage)
}

pub fn lit_formula_march_hi(fused: bool, geo_hi: bool, changing: &str, march: crate::shapes::Cross, stage: u32) -> String {
    lit_formula_march_with(Build::new(fused, geo_hi), changing, march, stage)
}

pub fn lit_formula_march_with(b: Build, changing: &str, march: crate::shapes::Cross, stage: u32) -> String {
    lit_formula_march_group(b, changing, march, stage, None)
}

/// A formula march's text; `group`: its shader's group in a stage-0 march binned by group (its
/// boxes alone, lit/formula_march.wgsl `F_GROUP`), else every box offered.
pub fn lit_formula_march_group(b: Build, changing: &str, march: crate::shapes::Cross, stage: u32, group: Option<u32>) -> String {
    first_hit(&Switches { fused: b.fused, geo_hi: b.geo_hi, ops_reg64: b.ops_reg64, fast_f32: b.fast_f32, ..Default::default() })
        + LIT_COMMON
        + &format!("const F_STAGE: u32 = {stage}u;\nconst F_GROUP: u32 = {}u;\n", group.unwrap_or(u32::MAX))
        + FORMULA_WALK
        + include_str!("lit/formula_march.wgsl")
        + &compiled_for(changing, march)
}

/// The binning of a stage-0 march's boxes by the group whose shader marches each
/// (`fbin_count`, `fbin_scatter`): `groups`, shapes.rs `formula_group_wgsl`.
pub fn lit_formula_bin_with(b: Build, groups: &str) -> String {
    first_hit(&Switches { fused: b.fused, parked: true, geo_hi: b.geo_hi, ops_reg64: b.ops_reg64, fast_f32: b.fast_f32, ..Default::default() })
        + LIT_COMMON
        + &cut(FORMULA_WALK, &["//Q:", "//J:"])
        + groups
}

/// The eye's pass as drawn: with the moving-frame body guesses it reads (`//P:`, lit/pre.rs).
pub fn eye_text() -> String {
    cut(include_str!("lit/eye.wgsl"), &["//P:"])
}

/// The moving lamp pass as drawn: with the moving-frame shadow-blocker guesses it reads (`//P:`, lit/pre.rs).
pub fn lamp_fast_text() -> String {
    cut(include_str!("lit/lamp.wgsl"), &["//P:"])
}

const FORMULA_WALK: &str = include_str!("lit/formula_walk.wgsl");
const LIT_COMMON: &str = include_str!("lit/common.wgsl");

/// The shade pass's own text: with short-range occlusion (`//A:`), with the
/// grain's code (`//B:`, only where some look has a grain: looks.rs `Finish`),
/// and in the studio with prefiltered HDR softbox IBL (`//I:`) and the floor's
/// ambient shade from its map (`//G:`, lit/ground.rs).
pub(crate) fn shade_text(ao: bool, grain: bool) -> String {
    shade_text_for(ao, grain, false)
}

pub(crate) fn shade_text_for(ao: bool, grain: bool, studio: bool) -> String {
    let marks: Vec<&str> = [(ao, "//A:"), (grain, "//B:"), (studio, "//I:"), (studio, "//G:")].into_iter().filter(|m| m.0).map(|m| m.1).collect();
    cut(include_str!("lit/shade.wgsl"), &marks)
}

/// The short-range occlusion pass's own text: in the studio (`//G:`) no short rays off the
/// floor, whose shade is its map's (shade.wgsl `ground_shade_at`).
pub(crate) fn ao_text_for(studio: bool) -> String {
    cut(include_str!("lit/ao.wgsl"), &["//G:"][..usize::from(studio)])
}

/// Short rays seldom have room to run the interpreter. Keep its registers
/// out of the common walk and replay only the pixels that can get to it.
pub(crate) fn ao_passes(b: Build, studio: bool, changing: Option<&str>, fitted: bool) -> Vec<String> {
    let own = ao_text_for(studio);
    let pass = |formula| lit_pixels(b, &own, formula, crate::shapes::Cross::Sampling);
    if fitted && changing.is_some_and(crate::interp::is_wgsl) {
        // The first sampling charge is eight points of 32 steps per
        // instruction, 256 steps per unit: the record's instruction count.
        // Packed counts and single-point charges above 65536 steps already
        // exceed AO_WORK (48). See cross_sampling.wgsl and shader.wgsl //AO:.
        const { assert!(crate::interp::COST == 32) }
        vec![cut(&pass(None), &["//AO:"]), cut(&pass(changing), &["//RETRY:"])]
    } else {
        vec![pass(changing)]
    }
}

/// The floor map uses fitted surfaces and the boxes enclosing formula surfaces
/// (web/src/shaders.ts `buildLitGround`). Its two rays per texel never run the interpreter.
pub fn ground_text(b: Build) -> String {
    let walk = Switches {
        fused: b.fused,
        geo_hi: b.geo_hi,
        ops_reg64: b.ops_reg64,
        fast_f32: b.fast_f32,
        unbounded: true,
        no_normal: true,
        no_cap: true,
        no_lod: true,
        ground_cache: true,
        ..Default::default()
    };
    walk_text(&walk, true) + LIT_COMMON + &cut(include_str!("lit/ground.wgsl"), &["//N:", "//CACHE:"])
}

pub fn lit_passes_hi(fused: bool, geo_hi: bool) -> Vec<(&'static str, String)> {
    vec![
        ("eye", lit_changing_for_hi(fused, geo_hi, &eye_text(), None, crate::shapes::Cross::Proof)),
        ("sheets", lit_changing_for_hi(fused, geo_hi, include_str!("lit/sheets.wgsl"), None, crate::shapes::Cross::Proof)),
        ("lamp", lit_changing_for_hi(fused, geo_hi, include_str!("lit/lamp.wgsl"), None, crate::shapes::Cross::Proof)),
        ("ao", lit_changing_for_hi(fused, geo_hi, include_str!("lit/ao.wgsl"), None, crate::shapes::Cross::Proof)),
        ("moving eye", lit_changing_with(Build::new(fused, geo_hi).moving(), &eye_text(), None, crate::shapes::Cross::Proof)),
        ("moving sheets", lit_moving_hi(fused, geo_hi, include_str!("lit/sheets.wgsl"), None, crate::shapes::Cross::Proof)),
        ("moving lamp", lit_moving_hi(fused, geo_hi, &lamp_fast_text(), None, crate::shapes::Cross::Proof)),
        ("moving lamp parked", lit_moving_parked_with(Build::new(fused, geo_hi), &lamp_fast_text())),
        ("moving ao", lit_moving_hi(fused, geo_hi, include_str!("lit/ao.wgsl"), None, crate::shapes::Cross::Proof)),
        ("shade", lit_changing_for_hi(fused, geo_hi, &shade_text(false, false), None, crate::shapes::Cross::Proof)),
        ("shade with ao", lit_changing_for_hi(fused, geo_hi, &shade_text(true, false), None, crate::shapes::Cross::Proof)),
        ("shade with ao and grain", lit_changing_for_hi(fused, geo_hi, &shade_text(true, true), None, crate::shapes::Cross::Proof)),
        ("shade with studio ibl", lit_changing_for_hi(fused, geo_hi, &shade_text_for(true, true, true), None, crate::shapes::Cross::Proof)),
        ("ao with ground map", lit_changing_for_hi(fused, geo_hi, &ao_text_for(true), None, crate::shapes::Cross::Proof)),
        ("ground cast", ground_text(Build::new(fused, geo_hi))),
        ("ground ao", crate::lit::ground::AO_WGSL.to_string()),
        ("plan sheets", PLAN_SHEETS.to_string()),
        ("veil fill", VEIL_FILL.to_string()),
        ("studio env prefilter", crate::lit::studio::ENV_WGSL.to_string()),
        ("final unsure tally", lit_changing_for_hi(fused, geo_hi, include_str!("lit/unsure.wgsl"), None, crate::shapes::Cross::Proof)),
    ]
}

pub fn fused(device: &wgpu::Device, queue: &wgpu::Queue) -> bool {
    let here = IN.with_borrow(|k| k.as_ref().map(|k| k.store.clone())).filter(|k| &k.device == device);
    let global = here.is_none() && KEEP.load(std::sync::atomic::Ordering::Relaxed);
    let asked = match &here {
        Some(k) => *k.asked.lock().unwrap(),
        None if global => ASKED.lock().unwrap().as_ref().filter(|(d, _)| d == device).map(|(_, f)| *f),
        None => None,
    };
    if let Some(f) = asked {
        return f;
    }
    let Ok(f) = crate::readback::gpu_errors(device, || fused_probe(device, queue)) else { return false };
    match &here {
        Some(k) => *k.asked.lock().unwrap() = Some(f),
        None if global => *ASKED.lock().unwrap() = Some((device.clone(), f)),
        None => {}
    }
    f
}

fn fused_probe(device: &wgpu::Device, queue: &wgpu::Queue) -> Result<bool, String> {
    #[allow(clippy::excessive_precision)]
    let pairs: [[f32; 2]; 8] = [
        [1.000_000_1, 1.000_000_1],
        [3.251_739_1, 2.613_087_5],
        [16_777_215.0, 1.000_000_1],
        [1e-3, 12_345.678],
        [-7.123_456, 9.876_543],
        [4097.0, 4097.0],
        [0.1, 0.1],
        [123_456.79, -0.001_234_567_9],
    ];
    let input =
        device.create_buffer(&wgpu::BufferDescriptor { label: None, size: 64, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
    queue.write_buffer(&input, 0, bytemuck::cast_slice(&pairs));
    let out = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: 32, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC, mapped_at_creation: false });
    let text = "@group(0) @binding(0) var<storage, read> pairs: array<vec2f, 8>;\n@group(0) @binding(1) var<storage, read_write> lost: array<f32, 8>;\n\
        @compute @workgroup_size(1) fn main() { for (var i = 0u; i < 8u; i++) { let a = pairs[i].x; let b = pairs[i].y; let p = bitcast<f32>(bitcast<u32>(a * b) ^ bitcast<u32>(lost[i])); lost[i] = fma(a, b, -p); } }";
    let module = module(device, "fused", text, true);
    let p = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &module,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &p.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry { binding: 0, resource: input.as_entire_binding() }, wgpu::BindGroupEntry { binding: 1, resource: out.as_entire_binding() }],
    });
    let mut enc = device.create_command_encoder(&Default::default());
    {
        let mut pass = enc.begin_compute_pass(&Default::default());
        pass.set_pipeline(&p);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(1, 1, 1);
    }
    queue.submit([enc.finish()]);
    let lost = crate::readback::try_read(device, queue, &out, 0, 32)?;
    Ok(pairs.iter().zip(lost.as_chunks::<4>().0).all(|(&[a, b], l)| (a as f64 * b as f64 - (a * b) as f64) as f32 == f32::from_le_bytes(*l)))
}

#[repr(C)]
#[derive(bytemuck::Pod, bytemuck::Zeroable, Clone, Copy, Debug, Default)]
pub struct Hit {
    pub t: f32,
    pub n: [f32; 3],
    pub cell: i32,
    pub inst: i32,
}
/// Maximum words stored in read-only storage buffer bank 0 (`prg`, binding 4): all a box's word can
/// name (28 bits, 1 GiB). Only a device that binds less has geometry beyond `geo_split`, which
/// overflows into `geo_hi` (binding 5, `rgba32uint` 2D array texture, 1024x1024 = 16 MiB/layer, up to
/// 256 layers = 4 GiB) using 0 additional storage buffer slots. A pass that reads both is another
/// text and slow to make: past 64 MiB, a printer's clear walls took NVIDIA's driver 9 s, and 15 s
/// with formulas, for 0.7 and 1.1 s from the buffer alone.
pub const GEO_BANK0_MAX_WORDS: u32 = 1 << 28;
pub const GEO_TEX_WIDTH: u32 = 1024;
pub const GEO_TEX_HEIGHT: u32 = 1024;
#[cfg(test)]
pub(crate) const GEO_TEX_LAYER_WORDS: u32 = GEO_TEX_WIDTH * GEO_TEX_HEIGHT * 4;

/// Choose Bank 0 word split (`<= GEO_BANK0_MAX_WORDS` and `<= max_binding_bytes / 4`, 4-word aligned when split).
pub fn geo_split_words(total_words: usize, max_binding_bytes: u64, cap_words: u32) -> u32 {
    let limit_words = ((max_binding_bytes / 4).min(cap_words as u64) as u32) & !3u32;
    let limit = limit_words.max(4);
    if total_words <= limit as usize { total_words as u32 } else { limit }
}

#[repr(C)]
#[derive(bytemuck::Pod, bytemuck::Zeroable, Clone, Copy, Debug, Default)]
pub struct Meta {
    pub aidx: u32,
    pub ops: u32,
    pub prg_len: u32,
    pub cell: f32,
    pub tree: u32,
    pub surf: u32,
    pub irec: u32,
    pub looks: u32,
    pub sky: u32,
    pub sum_at: u32,
    pub spare0: u32,
    pub geo_split: u32,
}
#[repr(C)]
#[derive(bytemuck::Pod, bytemuck::Zeroable, Clone, Copy, Debug, Default)]
pub struct FLay {
    pub cap: u32,
    pub carry_cap: u32,
    pub box_cap: u32,
    pub job_at: u32,
    pub list_at: u32,
    pub carry_at: u32,
    pub box_at: u32,
    /// fbin: a stage-0 march's boxes by group (lit/formula_walk.wgsl `fbin_scatter`), `box_cap` words.
    pub bin_at: u32,
}
#[repr(C)]
#[derive(bytemuck::Pod, bytemuck::Zeroable, Clone, Copy, Debug, Default)]
pub struct Round {
    pub head: [u32; 4],
    pub more: [u32; 4],
    pub pool: u32,
    pub shares: u32,
    pub spare: [u32; 2],
}
#[repr(C)]
#[derive(bytemuck::Pod, bytemuck::Zeroable, Clone, Copy, Debug, Default)]
pub struct FormulaJob {
    pub q: f32,
    pub unsure: f32,
    pub best: f32,
    pub near: f32,
    /// Packed `flags (bits 0..5) | n (bits 5..10) | base (bits 10..32)`.
    pub packed: u32,
    pub dtin: f32,
    pub dinst: u32,
    pub drec: u32,
    pub band: f32,
}
impl FormulaJob {
    pub const fn pack(flags: u32, n: u32, base: u32) -> u32 {
        (flags & 31) | ((n & 31) << 5) | (base << 10)
    }
    pub const fn flags(self) -> u32 {
        self.packed & 31
    }
}
pub const FORMULA_BOX_WORDS: u64 = 8;
pub const FORMULA_RES_WORDS: u64 = 4;
/// The word of `fatom` with the rounds that ran (lit/formula_walk.wgsl `F_USED`).
pub const F_USED: u64 = 10;
/// fctl (16 words) and the binned march's groups' counts, runs and cursors (`F_MAX_GROUPS` each).
pub const FORMULA_CTL_BYTES: u64 = 4 * (16 + 3 * F_MAX_GROUPS as u64);
pub const FORMULA_ARGS_BYTES: u64 = F_GROUP_ARGS + 16 * F_MAX_GROUPS as u64;
/// The most groups' shaders a stage-0 march bins its boxes among (lit/formula_walk.wgsl `F_MAX_GROUPS`).
pub const F_MAX_GROUPS: usize = 32;
pub const F_WALK_ARGS: u64 = 0;
pub const F_MARCH_ARGS: u64 = 4 * 4;
pub const F_PROOF_ARGS: u64 = 4 * 8;
pub const F_SETTLE_ARGS: u64 = 4 * 12;
/// The clear walls' tiles over a set of rows (lit/plan_sheets.wgsl), in the same buffer.
pub const F_SHEETS_ARGS: u64 = 4 * 16;
/// The painted pixels a browser's shade left to `shade_paint` (lit/plan_sheets.wgsl `plan_paint`;
/// web/src/layout.ts mirrors it).
pub const F_PAINT_ARGS: u64 = 4 * 20;
/// The binning of a march of several groups' shaders: a thread a box (lit/formula_walk.wgsl `fplan_bin`).
pub const F_BIN_ARGS: u64 = 4 * 24;
/// Group g's march, at `F_GROUP_ARGS + 16 * g` (lit/formula_walk.wgsl `fplan_groups`).
pub const F_GROUP_ARGS: u64 = 4 * 28;

#[repr(C)]
#[derive(bytemuck::Pod, bytemuck::Zeroable, Clone, Copy, Debug, Default)]
pub struct Seen {
    pub t: f32,
    pub n: [f32; 3],
    pub inst: i32,
    pub look: u32,
    pub flags: u32,
    pub sun: u32,
}

/// Whether `device` makes its shaders one at a time: on OpenGL, every call goes through one
/// context behind one lock, and wgpu panics where a thread waits 6 s for it (1 s under WGL),
/// which shaders compiling side by side queue past on a slow machine.
pub(crate) fn compiles_in_turn(device: &wgpu::Device) -> bool {
    device.adapter_info().backend == wgpu::Backend::Gl
}

fn module(device: &wgpu::Device, label: &str, text: &str, checked: bool) -> wgpu::ShaderModule {
    let desc = wgpu::ShaderModuleDescriptor { label: Some(label), source: wgpu::ShaderSource::Wgsl(text.into()) };
    if checked {
        device.create_shader_module(desc)
    } else {
        // SAFETY: shaders own their buffers and bound every loop by a count or data; checks add 1.3-2.9x cost on GB10.
        unsafe { device.create_shader_module_trusted(desc, wgpu::ShaderRuntimeChecks::unchecked()) }
    }
}

static KEEP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
#[doc(hidden)]
pub fn keep_pipelines() {
    KEEP.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// (None: not made, or being made by whoever has it locked.)
type Made = std::collections::HashMap<(String, bool, [u8; 32]), std::sync::Arc<std::sync::Mutex<Option<wgpu::ComputePipeline>>>>;

static KEPT: std::sync::Mutex<Option<(wgpu::Device, Made)>> = std::sync::Mutex::new(None);
static ASKED: std::sync::Mutex<Option<(wgpu::Device, bool)>> = std::sync::Mutex::new(None);

pub struct Keeper(std::sync::Arc<Store>);

struct Store {
    device: wgpu::Device,
    cache: Option<wgpu::PipelineCache>,
    made: std::sync::Mutex<Made>,
    asked: std::sync::Mutex<Option<bool>>,
}

/// Where this thread's shaders are kept, and how many were made since it entered, by it and the threads it gave `Keeping`.
#[derive(Clone)]
struct Here {
    store: std::sync::Arc<Store>,
    made: std::sync::Arc<std::sync::atomic::AtomicU32>,
    /// They are made before any model asks: counted for none.
    ahead: bool,
}

thread_local! {
    static IN: std::cell::RefCell<Option<Here>> = const { std::cell::RefCell::new(None) };
}

impl Keeper {
    pub fn new(device: &wgpu::Device, cache: Option<wgpu::PipelineCache>) -> Keeper {
        Keeper(std::sync::Arc::new(Store { device: device.clone(), cache, made: Default::default(), asked: Default::default() }))
    }

    pub fn enter(&self) -> Within {
        self.enter_as(false)
    }

    /// `enter`, for shaders made before a model asks for them (`lit::make_ahead`).
    pub(crate) fn enter_ahead(&self) -> Within {
        self.enter_as(true)
    }

    fn enter_as(&self, ahead: bool) -> Within {
        Within(IN.replace(Some(Here { store: self.0.clone(), made: Default::default(), ahead })))
    }
}

/// The shaders made since this thread entered a `Keeper`.
pub(crate) fn made_here() -> u32 {
    IN.with_borrow(|k| k.as_ref().map_or(0, |k| k.made.load(std::sync::atomic::Ordering::Relaxed)))
}

#[derive(Clone)]
pub struct Keeping(Option<Here>);

pub fn keeping_here() -> Keeping {
    Keeping(IN.with_borrow(|k| k.clone()))
}

impl Keeping {
    pub fn enter(&self) -> Within {
        Within(IN.replace(self.0.clone()))
    }
}

pub struct Within(Option<Here>);

impl Drop for Within {
    fn drop(&mut self) {
        IN.set(self.0.take());
    }
}

pub fn pipeline(device: &wgpu::Device, entry: &str, text: &str, checked: bool, cache: Option<&wgpu::PipelineCache>, kept: bool) -> wgpu::ComputePipeline {
    pipelines(device, &[entry], text, checked, cache, kept).remove(0)
}

/// The pipeline this thread's keeper has of `entry` of `text`, if it is made.
pub(crate) fn kept_pipeline(device: &wgpu::Device, entry: &str, text: &str, checked: bool) -> Option<wgpu::ComputePipeline> {
    use sha2::Digest;
    let here = IN.with_borrow(|k| k.clone()).filter(|k| &k.store.device == device)?;
    let key = (entry.to_string(), checked, sha2::Sha256::digest(text.as_bytes()).into());
    let slot = here.store.made.lock().unwrap().get(&key).cloned()?;
    let made = slot.try_lock().ok()?;
    made.clone()
}

/// A pipeline for each of `entries` of one text: its module is made once, for those not kept already.
/// One another thread is making is waited for, not made again (`lit::make_ahead`).
pub fn pipelines(device: &wgpu::Device, entries: &[&str], text: &str, checked: bool, cache: Option<&wgpu::PipelineCache>, kept: bool) -> Vec<wgpu::ComputePipeline> {
    use std::sync::atomic::Ordering::Relaxed;
    let here = IN.with_borrow(|k| k.clone()).filter(|k| &k.store.device == device);
    let global = here.is_none() && KEEP.load(Relaxed);
    let ahead = here.as_ref().is_some_and(|k| k.ahead);
    let hash = (kept && (here.is_some() || global)).then(|| {
        use sha2::Digest;
        <[u8; 32]>::from(sha2::Sha256::digest(text.as_bytes()))
    });
    let new_module = || {
        if !ahead {
            crate::lit::SHADERS_MADE.fetch_add(1, Relaxed);
        }
        module(device, entries[0], text, checked)
    };
    let made_module = std::cell::OnceCell::new();
    let make = |entry: &str, module: &wgpu::ShaderModule| {
        if let Some(k) = &here {
            k.made.fetch_add(1, Relaxed);
        }
        if !ahead {
            crate::lit::PIPELINES_MADE.fetch_add(1, Relaxed);
        }
        let began = std::time::Instant::now();
        let p = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some(entry),
            layout: None,
            module,
            entry_point: Some(entry),
            compilation_options: wgpu::PipelineCompilationOptions { zero_initialize_workgroup_memory: false, ..Default::default() },
            cache: here.as_ref().map_or(cache, |k| k.store.cache.as_ref()),
        });
        // (Which pass a driver new to a scene's shaders takes its time over.)
        if std::env::var_os("WFH_OPEN_TIMES").is_some() {
            eprintln!("ink_open: the driver made {entry} in {:.3} s", began.elapsed().as_secs_f64());
        }
        p
    };
    entries
        .iter()
        .map(|&entry| {
            let Some(hash) = hash else { return make(entry, made_module.get_or_init(new_module)) };
            let key = (entry.to_string(), checked, hash);
            let slot = match &here {
                Some(k) => k.store.made.lock().unwrap().entry(key).or_default().clone(),
                None => {
                    let mut k = KEPT.lock().unwrap();
                    if k.as_ref().is_none_or(|(d, _)| d != device) {
                        *k = Some((device.clone(), Made::new()));
                    }
                    k.as_mut().unwrap().1.entry(key).or_default().clone()
                }
            };
            let mut slot = slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(p) = &*slot {
                return p.clone();
            }
            // Only a sound one is kept. One that is not is made once more, for its error to reach whoever asked for it.
            match crate::readback::gpu_errors(device, || Ok(make(entry, made_module.get_or_init(new_module)))) {
                Ok(p) => slot.insert(p).clone(),
                Err(_) => make(entry, &new_module()),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_failed_reading_of_the_fma_probe_is_not_kept() {
        let _gpu = crate::gpu_test_lock();
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
            eprintln!("SKIPPED: no GPU here");
            return;
        };
        let device = || pollster::block_on(adapter.request_device(&Default::default())).unwrap();
        let (gone, gone_queue) = device();
        let keeper = super::Keeper::new(&gone, None);
        {
            let _within = keeper.enter();
            gone.destroy();
            assert!(!super::fused(&gone, &gone_queue), "a device let go of read as fused");
            assert_eq!(*keeper.0.asked.lock().unwrap(), None, "a failed reading kept");
        }
        let (live, live_queue) = device();
        let keeper = super::Keeper::new(&live, None);
        let _within = keeper.enter();
        let fused = super::fused(&live, &live_queue);
        assert_eq!(*keeper.0.asked.lock().unwrap(), Some(fused), "a reading that worked not kept");
    }
}
