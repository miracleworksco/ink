//! A model on the GPU: its scene, passes and light, drawn from an eye.

use crate::lit::looks::{NO_TREE, Tables, linear};
use crate::lit::shots::{self, CLEAR, Cam, GROUND, LOOKS, Lit, QUICK, SHADOW, Shot};
use crate::lit::studio::StudioPreset;
use crate::lit::{GBUF_BYTES, Passes, VEIL_BYTES};
use crate::motion::Table;
use crate::readback;
use crate::scene::{Scene, TNode, refit, tree_cost};
use crate::viewer::nav::{Lens, Pose};
use crate::viewer::view::Look;
use std::time::Instant;

mod band;
mod clock;
mod gpu;
mod modes;
pub use band::{Drew, WORK};
pub(crate) use band::{PendingBand, PictureDraw, counts_fit};
pub use clock::Clock;
pub use gpu::{Gpu, SharedGpu, instance_descriptor};
pub use modes::{GHOSTED, InstanceMode};
use modes::{effective_colors, ghosts_alone_clear, is_leaf, shown_irec, shown_room, shown_trees};

pub struct Model {
    scene: Scene,
    pub passes: Passes,
    shot: Shot,
    studio: StudioPreset,
    light: Lit,
    pub ready_s: f64,
    pub shaders_made: u32,
    speed_up_started: bool,
    motion: Option<Motion>,
    pub(crate) bands: std::cell::Cell<f64>,
    /// The formula rounds the next moving picture drawn in one submission runs, and those the last did, where it counts them.
    rounds: std::cell::Cell<crate::lit::RoundsUsed>,
    ran: std::cell::Cell<Option<crate::lit::RoundsUsed>>,
    pub cam: Cam,
    pub jitter: (f64, f64),
    pub lamp_yaw: Option<f64>,
    slice: Option<([f64; 3], [f64; 3])>,
    pub names: Vec<String>,
    /// `PartInfo::piece_of`, an instance.
    pub piece_of: Vec<Option<u32>>,
    /// Its strands, for who shows it to take.
    pub strands: Option<crate::strands::Opened>,
    /// Where their rods are, by the instance each strand's begin at, and that they have moved since they were placed.
    rods: Vec<(usize, Option<Vec<crate::strands::Rod>>)>,
    rods_moved: bool,
    base_irec: Vec<[u32; 4]>,
    base_looks: Vec<[f32; 8]>,
    colors: Vec<Option<[f32; 3]>>,
    modes: Vec<InstanceMode>,
    ghosts_alone_clear: bool,
    all_root: u32,
    ghost_root: u32,
    /// A part moved, visibility changed or the cut moved since the last floor map.
    ground_dirty: bool,
    /// Only bodies that move are anywhere they were not when it was made.
    ground_kept: bool,
    /// The trees shown, to be fitted to where the bodies move while it plays (`at_time`).
    trees: Vec<TNode>,
    /// What they and the scene's own cost when made, and that they are fitted since.
    trees_cost: [f64; 2],
    loose: bool,
}

/// The light of a picture of the scene between `lo` and `hi`, its lamp turned `yaw` degrees.
fn lighting(passes: &Passes, shot: &Shot, studio: StudioPreset, (lo, hi): ([f32; 3], [f32; 3]), yaw: f32) -> Lit {
    if passes.studio_preset().is_some() { shots::light_studio(shot, studio, lo, hi, yaw, 0, passes.roots) } else { shots::light(shot, lo, hi, yaw, 0, passes.roots) }
}

/// The box round `rods`.
fn boxed<'a>(rods: impl Iterator<Item = &'a crate::strands::Rod>) -> Option<([f32; 3], [f32; 3])> {
    let half = [0.5, 1.0, 1.0].map(|h| (h * crate::strands::ROD) as f32);
    let each = rods.map(|(xf, _)| {
        let reach: [f32; 3] = std::array::from_fn(|r| (0..3).map(|k| (xf[r * 4 + k] * half[k]).abs()).sum());
        (std::array::from_fn(|r| xf[r * 4 + 3] - reach[r]), std::array::from_fn(|r| xf[r * 4 + 3] + reach[r]))
    });
    each.reduce(|(l, h): ([f32; 3], [f32; 3]), (lo, hi)| (std::array::from_fn(|k| l[k].min(lo[k])), std::array::from_fn(|k| h[k].max(hi[k]))))
}

struct Motion {
    table: Table,
    placed: Option<(usize, f64)>,
}

impl Model {
    pub fn new(
        gpu: &Gpu,
        mut scene: Scene,
        mut tables: Tables,
        pixels: u64,
        motion: Option<Table>,
        march: crate::shapes::March,
        (rods, span): (&[usize], Option<(f64, f64)>),
    ) -> Result<Model, String> {
        let _within = gpu.keeper.enter();
        let t = Instant::now();
        tables.trees.resize(tables.trees.len().max(shown_room(&scene.tlas, rods.len())), bytemuck::Zeroable::zeroed());
        let base_count = tables.looks.len();
        tables.looks.resize(base_count + tables.irec.len(), [0.0; 8]);
        scene.moves = scene.inst_body.iter().map(|&b| scene.placing[b as usize].deforming).collect();
        for i in motion.iter().flat_map(Table::moving) {
            scene.moves[i] = true;
        }
        for &i in rods {
            scene.moves[i] = true;
        }
        let mut passes = Passes::new_for(&gpu.device, &gpu.queue, &scene, &tables, pixels, false, march).map_err(|e| format!("{}: {e}", gpu.name()))?;
        passes.prepare_eye_updates();
        let shaders_made = crate::frame::made_here();
        let uploaded = crate::readback::gpu_errors(&gpu.device, || Ok(gpu.queue.submit([])))?;
        gpu.wait_for(Some(uploaded))?;
        passes.make_moving(&mut gpu.workers.lock().unwrap_or_else(|e| e.into_inner()));
        gpu.save_pipelines();
        (scene.tree, scene.meta, scene.surf) = Default::default();
        let shot = Shot { flags: LOOKS | CLEAR | QUICK | SHADOW | GROUND, mode: 0, ..Shot::default() };
        let studio = passes.studio_preset().unwrap_or_default();
        let light = lighting(&passes, &shot, studio, (scene.lo, scene.hi), 0.0);
        if let (Some(m), Some(c)) = (&motion, &scene.moving) {
            c.agrees(&m.times)?;
        }
        let motion = motion.or_else(|| {
            let m = scene.moving.as_ref().filter(|m| m.t1 > m.t0 && (m.moment_words() > 0 || m.parts.iter().any(|p| p.bodies.len() > 1)))?;
            Some(Table::made(vec![m.t0, m.t1], vec![scene.xf.clone(); 2]))
        });
        let motion = motion.or_else(|| span.filter(|s| s.1 > s.0).map(|(t0, t1)| Table::made(vec![t0, t1], vec![scene.xf.clone(); 2])));
        let motion = motion.map(|table| Motion { table, placed: None });
        tables.looks.truncate(base_count);
        tables.looks.shrink_to_fit();
        Ok(Model {
            scene,
            passes,
            shot,
            studio,
            light,
            ready_s: t.elapsed().as_secs_f64(),
            shaders_made,
            speed_up_started: false,
            motion,
            bands: Default::default(),
            rounds: std::cell::Cell::new(crate::lit::RoundsUsed::ALL),
            ran: Default::default(),
            cam: bytemuck::Zeroable::zeroed(),
            jitter: (0.0, 0.0),
            lamp_yaw: None,
            slice: None,
            names: Vec::new(),
            piece_of: Vec::new(),
            strands: None,
            rods: Vec::new(),
            rods_moved: false,
            base_irec: tables.irec,
            base_looks: tables.looks,
            colors: Vec::new(),
            modes: Vec::new(),
            ghosts_alone_clear: false,
            all_root: 0,
            ghost_root: NO_TREE,
            ground_dirty: true,
            ground_kept: false,
            trees: Vec::new(),
            trees_cost: [0.0; 2],
            loose: false,
        })
    }

    pub(crate) fn start_speed_up(&mut self, gpu: &Gpu) {
        if !self.speed_up_started && self.scene.marched > 0 {
            self.speed_up_started = true;
            let _within = gpu.keeper.enter();
            self.passes.speed_up(&gpu.device);
        }
    }

    pub fn set_studio(&mut self, gpu: &Gpu, preset: StudioPreset) {
        self.studio = preset;
        let _within = gpu.keeper.enter();
        self.passes.set_studio(&gpu.device, &gpu.queue, preset);
    }

    /// Some of it is shown a ghost, and nothing clear is much of what is shown as it is: what is clear is traced with the ghosts,
    /// as coarsely (`pace::with_ghosts`), which a motor's lamp may be and a window looked at may not.
    pub fn ghosts_alone_clear(&self) -> bool {
        self.ghosts_alone_clear
    }

    pub fn modes(&self) -> &[InstanceMode] {
        &self.modes
    }

    pub fn set_modes(&mut self, gpu: &Gpu, modes: &[InstanceMode]) -> bool {
        let n = self.scene.inst_body.len();
        let mut modes: Vec<InstanceMode> = modes.iter().copied().take(n).collect();
        while modes.last() == Some(&InstanceMode::Solid) {
            modes.pop();
        }
        if modes == self.modes {
            return false;
        }
        self.modes = modes;
        self.show(gpu);
        self.ground_kept = false;
        true
    }

    pub(crate) fn colors(&self) -> &[Option<[f32; 3]>] {
        &self.colors
    }

    pub(crate) fn set_colors(&mut self, gpu: &Gpu, colors: &[Option<[f32; 3]>]) -> bool {
        let colors = effective_colors(colors, self.base_irec.len());
        if colors == self.colors {
            return false;
        }
        let overrides: Vec<[f32; 8]> = colors
            .iter()
            .zip(&self.base_irec)
            .map(|(color, record)| match color {
                Some([r, g, b]) => {
                    let base = self.base_looks[record[1] as usize];
                    [linear(*r), linear(*g), linear(*b), 0.0, 0.45, base[5], base[6], 0.0]
                }
                None => [0.0; 8],
            })
            .collect();
        self.colors = colors;
        self.passes.set_looks_at(&gpu.queue, self.base_looks.len(), &overrides);
        self.passes.set_irec(&gpu.queue, &shown_irec(&self.base_irec, &self.modes, &self.colors, self.base_looks.len()));
        true
    }

    /// The shaders its pictures are short of, asked for beside them.
    pub(crate) fn make_moving(&self, gpu: &Gpu) {
        let _within = gpu.keeper.enter();
        self.passes.make_moving(&mut gpu.workers.lock().unwrap_or_else(|e| e.into_inner()));
    }

    fn show(&mut self, gpu: &Gpu) {
        let (trees, roots) = shown_trees(&self.scene.tlas, &self.base_irec, &self.modes);
        let irec = shown_irec(&self.base_irec, &self.modes, &self.colors, self.base_looks.len());
        self.passes.show(&gpu.queue, &trees, &irec, [roots[1], roots[2]]);
        self.ghosts_alone_clear = ghosts_alone_clear(&self.scene.tlas, &self.base_irec, &self.modes);
        // (The first ghost drawn from a formula: what marches it, beside the pictures.)
        self.make_moving(gpu);
        (self.all_root, self.ghost_root) = (roots[0], roots[3]);
        self.ground_dirty = true;
        self.trees_cost = [tree_cost(&self.scene.tlas), tree_cost(&trees)];
        (self.trees, self.loose) = (trees, false);
    }

    /// The cut through the model: through `origin`, keeping the side `normal` points to.
    pub fn set_slice(&mut self, slice: Option<([f64; 3], [f64; 3])>) {
        self.ground_dirty |= slice != self.slice;
        self.ground_kept &= slice == self.slice;
        self.slice = slice;
    }

    fn veiled(&self) -> bool {
        self.light.flags & CLEAR != 0 && self.light.clear != NO_TREE
    }

    pub(crate) fn pick_pixel(&self, gpu: &Gpu, i: u64) -> Result<PickPixel, String> {
        gpu.check_alive()?;
        let veiled = self.veiled();
        let veil_at = GBUF_BYTES;
        let bytes = veil_at + if veiled { VEIL_BYTES } else { 0 };
        let dst = readback::landing(&gpu.device, bytes);
        let mut enc = gpu.device.create_command_encoder(&Default::default());
        enc.copy_buffer_to_buffer(&self.passes.gbuf, i * GBUF_BYTES, &dst, 0, GBUF_BYTES);
        if veiled {
            enc.copy_buffer_to_buffer(&self.passes.veil, i * VEIL_BYTES, &dst, veil_at, VEIL_BYTES);
        }
        let b = readback::try_fetch(&gpu.device, &gpu.queue, enc, &dst)?;
        let word = |base: u64, k: usize| {
            let at = base as usize + 4 * k;
            u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
        };
        let hit = |base, t, inst| {
            let i = word(base, inst);
            ((i as i32) >= 0).then(|| (f32::from_bits(word(base, t)), i))
        };
        let flags = word(0, 6);
        Ok(PickPixel {
            flags,
            solid: hit(0, 0, 4),
            veil: if veiled && flags & (1 | 4) == 1 {
                const UNSURE_HIT: u32 = 0x40000000;
                const VEIL_EXIT: u32 = 0x20000000;
                hit(veil_at, 3, 7).map(|(t, inst)| (t, inst & !(UNSURE_HIT | VEIL_EXIT), inst & UNSURE_HIT == 0))
            } else {
                None
            },
        })
    }

    pub fn instance_bounds(&self) -> Vec<Option<([f32; 3], [f32; 3])>> {
        let mut out = vec![None; self.scene.inst_body.len()];
        for n in self.scene.tlas.iter().filter(|n| is_leaf(n)) {
            if let Some(o) = out.get_mut(n.a as usize) {
                *o = Some((n.lo, n.hi));
            }
        }
        out
    }

    /// The corners of a box round what is drawn of each placed body at `t`, turned as it is then. Nothing shown changes.
    pub(crate) fn corners_at(&self, t: f64) -> Vec<[f64; 3]> {
        let s = &self.scene;
        let xf = self.strung(self.motion.as_ref().map_or_else(|| s.xf.clone(), |m| m.table.at(t).1));
        let mut shown = s.shown.clone();
        for (body, w) in s.moving.iter().flat_map(|m| m.shown(t.clamp(m.t0, m.t1))) {
            shown[body as usize] = w;
        }
        let hidden = |i: usize| self.modes.get(i) == Some(&InstanceMode::Hidden);
        let placed = xf.iter().zip(&s.inst_body).enumerate().filter(|(i, _)| !hidden(*i)).map(|(_, (xf, &b))| (xf.map(f64::from), &s.placing[shown[b as usize] as usize]));
        placed
            // (Nor a rod that is nowhere yet, which has no size.)
            .filter(|(x, p)| !p.empty && [0, 4, 8].iter().any(|&k| x[k] != 0.0))
            .flat_map(|(x, p)| {
                (0..8).map(move |c| {
                    let p: [f64; 3] = std::array::from_fn(|k| f64::from(if c >> k & 1 == 1 { p.bounds.1[k] } else { p.bounds.0[k] }));
                    std::array::from_fn(|r| x[r * 4] * p[0] + x[r * 4 + 1] * p[1] + x[r * 4 + 2] * p[2] + x[r * 4 + 3])
                })
            })
            .collect()
    }

    pub fn instance_origins(&self) -> Vec<[f32; 3]> {
        self.scene.xf.iter().map(|x| [x[3], x[7], x[11]]).collect()
    }

    /// The instance that stands for the part `i` is of: a belt's, for a tooth.
    pub(crate) fn whole(&self, i: u32) -> u32 {
        self.piece_of.get(i as usize).copied().flatten().unwrap_or(i)
    }

    pub fn span(&self) -> Option<(f64, f64, usize)> {
        let t = &self.motion.as_ref()?.table.times;
        Some((t[0], *t.last().unwrap(), t.len()))
    }

    /// Where each body is placed now, for a model whose parts move (none for one that cannot).
    pub(crate) fn placements(&self) -> Option<&[[f32; 12]]> {
        (self.motion.is_some() || !self.rods.is_empty()).then_some(&self.scene.xf[..])
    }

    /// How each placed body moved from `before` (seen from `eye_before`) to now (seen from
    /// `eye_now`), for the window's history (shade.rs `rigid_motion`).
    pub(crate) fn rigid_motion(&self, before: &[[f32; 12]], eye_before: [f64; 3], eye_now: [f64; 3]) -> Vec<[f32; 12]> {
        let deforming: Vec<_> = self.scene.inst_body.iter().map(|&b| self.scene.placing[b as usize].deforming).collect();
        crate::viewer::shade::rigid_motion(before, &self.scene.xf, &deforming, eye_before, eye_now)
    }

    /// The model is at least as large as from `lo` to `hi`.
    pub(crate) fn grow(&mut self, (lo, hi): ([f32; 3], [f32; 3])) {
        let was = self.bounds();
        self.scene.lo = std::array::from_fn(|k| was.0[k].min(lo[k]));
        self.scene.hi = std::array::from_fn(|k| was.1[k].max(hi[k]));
        // (The floor's map is laid over the model: of another size, no texel is where it was.)
        self.ground_kept &= self.bounds() == was;
    }

    pub(crate) fn set_rods(&mut self, slots: &[usize], rods: crate::strands::Rods) {
        self.scene.turns.resize(self.scene.inst_body.len(), 0.0);
        for (&s, r) in slots.iter().zip(&rods) {
            for (k, (_, turn)) in r.iter().flatten().enumerate() {
                self.scene.turns[s + k] = *turn;
            }
        }
        // The model is as large as where they have been: the floor is under them, and a view of it all has them in it.
        if self.rods.is_empty() && slots.len() * crate::strands::PIECES == self.scene.inst_body.len() && rods.iter().any(Option::is_some) {
            // (Of strands alone, it was nowhere.)
            (self.scene.lo, self.scene.hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
            self.ground_kept = false;
        }
        if let Some(all) = boxed(rods.iter().flatten().flatten()) {
            self.grow(all);
        }
        if !self.rods.is_empty() || rods.iter().any(Option::is_some) {
            self.rods = slots.iter().copied().zip(rods).collect();
        }
        self.rods_moved = true;
    }

    pub(crate) fn rods_box(&self) -> Option<([f32; 3], [f32; 3])> {
        boxed(self.rods.iter().filter_map(|(_, r)| r.as_ref()).flatten())
    }

    /// `xf`, its strands where they were last settled.
    fn strung(&self, mut xf: Vec<[f32; 12]>) -> Vec<[f32; 12]> {
        for (s, rods) in &self.rods {
            for k in 0..crate::strands::PIECES {
                xf[s + k] = rods.as_ref().map_or([0.0; 12], |r| r[k].0);
            }
        }
        xf
    }

    /// Whether what moves has its place in the scene for `t`, and for where its strands are.
    pub(crate) fn rods_moved(&self) -> bool {
        self.rods_moved
    }

    /// The bodies placed where they are at `t`: which moment, and whether any moved. `moving`: for a
    /// picture among many, whose trees may be the last ones fitted to where the bodies are now, a
    /// fortieth of making them; one at rest is of trees made for it, however it came there.
    pub fn at_time(&mut self, gpu: &Gpu, t: f64, moving: bool) -> Option<(usize, f64, bool)> {
        let strung = std::mem::take(&mut self.rods_moved);
        let Some(m) = self.motion.as_mut() else {
            if strung || (!moving && self.loose) {
                let xf = self.strung(self.scene.xf.clone());
                self.place(gpu, t, &xf, moving);
            }
            return None;
        };
        let was = m.placed;
        if let Some((k, at)) = was
            && at == t
            && !strung
            && (moving || !self.loose)
        {
            return Some((k, t, false));
        }
        let (k, xf) = m.table.at(t);
        m.placed = Some((k, t));
        let xf = self.strung(xf);
        self.place(gpu, t, &xf, moving);
        Some((k, t, strung || was.is_none_or(|w| w.1 != t)))
    }

    fn place(&mut self, gpu: &Gpu, t: f64, xf: &[[f32; 12]], moving: bool) {
        if !(moving && self.fit_trees(gpu, t, xf)) {
            self.scene.place(t, xf);
            self.show(gpu);
        }
    }

    /// The trees fitted to the bodies at `xf`: false where they are to be made again, for bodies
    /// moved so far that a ray would cost a fifth more.
    fn fit_trees(&mut self, gpu: &Gpu, t: f64, xf: &[[f32; 12]]) -> bool {
        const LOOSER: f64 = 1.2;
        if self.trees.is_empty() || !self.scene.place_loosely(t, xf) || !refit(&mut self.trees, self.scene.world_bounds()) {
            return false;
        }
        let now = [tree_cost(&self.scene.tlas), tree_cost(&self.trees)];
        if (0..2).any(|k| now[k] > LOOSER * self.trees_cost[k]) {
            return false;
        }
        self.passes.show_moved(&gpu.queue, &self.trees);
        (self.ground_dirty, self.loose) = (true, true);
        true
    }

    pub(crate) fn has_fitted_geometry(&self) -> bool {
        self.scene.marched < self.scene.boxes
    }
    pub fn bounds(&self) -> ([f32; 3], [f32; 3]) {
        (self.scene.lo, self.scene.hi)
    }

    pub fn make_room(&mut self, gpu: &Gpu, pixels: u64) -> Result<bool, String> {
        if pixels.checked_mul(VEIL_BYTES).is_none() {
            return Err(format!("{}: {pixels} pixels exceed max_buffer_size", gpu.name()));
        }
        self.passes.make_room(&gpu.device, &gpu.queue, pixels).map_err(|e| format!("{}: {e}", gpu.name()))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn look(&mut self, gpu: &Gpu, clock: &Clock, pose: &Pose, lens: &Lens, (w, h): (u32, u32), look: Look, shift: Shift) {
        let (r, u, mut f) = pose.axes();
        let (jx, jy) = shift.jitter;
        let (sx, sy) = (2.0 * jx / w as f64 * lens.w / lens.h * lens.scale, -2.0 * jy / h as f64 * lens.scale);
        f = std::array::from_fn(|k| f[k] + r[k] * sx + u[k] * sy);
        let v4 = |v: [f64; 3]| [v[0] as f32, v[1] as f32, v[2] as f32, 0.0];
        let cam = Cam { eye: v4(pose.eye), right: v4(r), up: v4(u), fwd: v4(f), scale: lens.scale as f32, aspect: (lens.w / lens.h) as f32, width: w, height: h };
        (self.cam, self.jitter) = (cam, shift.jitter);
        let yaw = *self.lamp_yaw.get_or_insert(pose.yaw);
        self.light = lighting(&self.passes, &self.shot, self.studio, (self.scene.lo, self.scene.hi), yaw as f32);
        if self.passes.studio_preset().is_some() && look == Look::Real && shift.sample > 1 {
            let [x, y, z, _] = self.light.sun;
            self.light.sun[..3].copy_from_slice(&soft_light_dir([x, y, z], shift.sample));
        }
        if let Some((o, n)) = self.slice {
            let h: f64 = (0..3).map(|k| (pose.eye[k] - o[k]) * n[k]).sum();
            if h.is_finite() {
                self.light.slice = [n[0] as f32, n[1] as f32, n[2] as f32, h.clamp(-1e30, 1e30) as f32];
            }
        }
        let ghosts = if self.ghost_root != NO_TREE { CLEAR } else { 0 };
        match look {
            Look::Plain => (self.light.flags, self.light.solid, self.light.clear) = (ghosts, self.all_root, self.ghost_root),
            Look::Draft => (self.light.flags, self.light.solid, self.light.clear) = ((self.light.flags & !(CLEAR | SHADOW)) | ghosts, self.passes.roots[0], self.ghost_root),
            Look::Real => {}
        }
        self.light.sample = shift.sample;
        if look == Look::Real && shift.sample > 0 && shift.ao {
            self.light.flags |= shots::AO;
        }
        // Exact at rest; moving, a subtree smaller than a pixel or few on screen is drawn as
        // one proxy body, the more the more bodies (web/src/renderer/plan.ts's auto LOD).
        // (Below 4,000 none: a robot's 1,155 bodies were 0.79 ms slower moving with 1.5 px on
        // an M4, and collapsed almost nothing.)
        let n = self.scene.inst_body.len();
        let lod_px = match n {
            _ if !self.passes.moving() => 0.0,
            40_000.. => 4.0,
            4_000.. => 2.5,
            _ => 0.0,
        };
        self.passes.set_lod_rad(lod_px * 2.0 * lens.scale as f32 / h.max(1) as f32);
        self.passes.set_model(&gpu.queue, &mut self.scene, pose.eye, &cam, &self.light);
        // The floor's map made again, from the scene just set, where something it shows has changed
        // (never for the eye's moves: it is the same from every eye), and only where the floor is
        // drawn (its solid tree the picture's own).
        let timed = || clock.writes(clock::GROUND);
        let bounds = (self.scene.lo, self.scene.hi);
        if self.ground_dirty && self.light.flags & GROUND != 0 && self.passes.bake_ground(&gpu.device, &gpu.queue, bounds, self.ground_kept, &timed) {
            (self.ground_dirty, self.ground_kept) = (false, true);
        }
    }

    pub fn floor_z(&self) -> Option<f32> {
        (self.light.flags & GROUND != 0).then_some(self.light.sky_e[3])
    }

    pub fn floor(&self, eye: [f64; 3], dir: [f64; 3]) -> Option<f64> {
        let t = (self.light.sky_e[3] as f64 - eye[2]) / dir[2];
        let out = (0..2).map(|k| (eye[k] + dir[k] * t - self.light.centre[k] as f64).powi(2)).sum::<f64>().sqrt();
        (dir[2] < 0.0 && t > 0.0 && out < 0.8 * self.light.centre[3] as f64).then_some(t)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Shift {
    pub sample: u32,
    pub ao: bool,
    pub jitter: (f64, f64),
}

pub(crate) struct PickPixel {
    pub flags: u32,
    pub solid: Option<(f32, u32)>,
    pub veil: Option<(f32, u32, bool)>,
}

pub fn jitter(k: u32) -> (f64, f64) {
    fn halton(mut i: u32, base: u32) -> f64 {
        let (mut f, mut r) = (1.0, 0.0);
        while i > 0 {
            f /= base as f64;
            r += f * (i % base) as f64;
            i /= base;
        }
        r
    }
    if k <= 1 { (0.0, 0.0) } else { (halton(k - 1, 2) - 0.5, halton(k - 1, 3) - 0.5) }
}

/// Studio softbox penumbra jitter across resting samples (mirrors `web/src/jitter.ts` `softLightDir`).
/// Sample 1 uses the exact key-light direction so frame 1 at rest matches moving frames with zero pop.
pub fn soft_light_dir(base: [f32; 3], sample: u32) -> [f32; 3] {
    const R2_G: f64 = 1.324717957244746;
    const CONE_RAD: f64 = 0.052;
    if sample <= 1 {
        return base;
    }
    let n = (sample - 1) as f64;
    let u = (n / R2_G).fract();
    let v = (n / (R2_G * R2_G)).fract();
    let ramp = (n / 6.0).min(1.0);
    let r = u.sqrt() * (CONE_RAD * ramp).tan();
    let phi = std::f64::consts::TAU * v;
    let b0 = [base[0] as f64, base[1] as f64, base[2] as f64];
    let up = if b0[2].abs() > 0.99 { [1.0, 0.0, 0.0] } else { [0.0, 0.0, 1.0] };
    let tx = up[1] * b0[2] - up[2] * b0[1];
    let ty = up[2] * b0[0] - up[0] * b0[2];
    let tz = up[0] * b0[1] - up[1] * b0[0];
    let tl = (tx * tx + ty * ty + tz * tz).sqrt();
    let t = [tx / tl, ty / tl, tz / tl];
    let bt = [b0[1] * t[2] - b0[2] * t[1], b0[2] * t[0] - b0[0] * t[2], b0[0] * t[1] - b0[1] * t[0]];
    let (cp, sp) = (phi.cos(), phi.sin());
    let dx = b0[0] + r * (cp * t[0] + sp * bt[0]);
    let dy = b0[1] + r * (cp * t[1] + sp * bt[1]);
    let dz = b0[2] + r * (cp * t[2] + sp * bt[2]);
    let dl = (dx * dx + dy * dy + dz * dz).sqrt();
    [(dx / dl) as f32, (dy / dl) as f32, (dz / dl) as f32]
}

#[cfg(test)]
mod tests {

    fn translates(text: &str) {
        let module = naga::front::wgsl::parse_str(text).unwrap_or_else(|e| panic!("{}", e.emit_to_string(text)));
        let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(&module).expect("valid");
        naga::back::spv::write_vec(&module, &info, &Default::default(), None).expect("SPIR-V, for Vulkan");
        // MSL 2.0, as wgpu writes for Apple GPUs.
        let msl = naga::back::msl::Options { lang_version: (2, 0), ..Default::default() };
        naga::back::msl::write_string(&module, &info, &msl, &Default::default()).expect("MSL, for Metal");
        let mut hlsl = String::new();
        let (options, pipeline) = (naga::back::hlsl::Options::default(), naga::back::hlsl::PipelineOptions::default());
        naga::back::hlsl::Writer::new(&mut hlsl, &options, &pipeline).write(&module, &info, None).expect("HLSL, for DX12");
    }

    #[test]
    fn the_windows_own_shaders_translate_for_vulkan_metal_and_dx12() {
        for t in [crate::viewer::shade::PLAIN, crate::viewer::shade::SHOW, crate::viewer::readout::TEXT, crate::viewer::arrows::ARROWS] {
            translates(t);
        }
    }
}
