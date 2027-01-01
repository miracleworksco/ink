use super::compile::{LazyPass, Marches, Pass, SplitSheets, Walk, formula_stages, sheets_pass};
use super::shots::{CLEAR, Cam, Lit};
use super::{
    AO_PASS, Counts, F_BETWEEN, F_MARCH, F_PROOF, F_WALK, FORMULA_SLOTS, FRAME_PASSES, LEFT_BYTES, Ladder, MOVING_EYE, MOVING_ROUNDS, PASS_NAMES, Passes, RoundsUsed, Set, Stage,
    looks, shots,
};
use crate::frame;
use crate::scene::Scene;
use crate::shapes::Cross;

impl Passes {
    pub(super) fn ensure_lazy<'a>(&'a self, lazy: &'a LazyPass) -> &'a Pass {
        lazy.get_or_init(&self.device, self.checked, |p| {
            let pre = self.pre.borrow();
            *p.group.borrow_mut() = Some(self.group(&self.device, &pre, &p.pipeline, &p.bindings));
        })
    }

    /// The first walk's clear walls' pass, made now if it is not yet.
    pub(super) fn make_sheets(&self) {
        let (cross, walk) = &self.walk[0];
        self.ensure_walk_sheets(walk, *cross);
    }

    fn ensure_walk_sheets<'a>(&'a self, w: &'a Walk, cross: Cross) -> &'a Pass {
        w.sheets.get_or_init(|| {
            let text = self.sheet_texts.as_ref().map(|t| t.marching(cross)).or_else(|| self.changing.as_deref().filter(|_| self.formula.is_none()).map(|c| (c, cross, true)));
            let p = sheets_pass(&self.device, self.checked, self.build, text);
            let pre = self.pre.borrow();
            *p.group.borrow_mut() = Some(self.group(&self.device, &pre, &p.pipeline, &p.bindings));
            p
        })
    }

    /// The clear walls' two passes, where they are sampled and some of what is shown clear is drawn from formulas, or no
    /// other pass is there for what is not.
    pub(super) fn split_now(&self) -> Option<&SplitSheets> {
        self.split.as_ref().filter(|_| (self.sheet_formulas.get() || self.lean_sheets.is_none()) && self.march_now == crate::shapes::March::Sampling)
    }

    pub(super) fn pick(&self, k: usize) -> &Pass {
        let want = if self.first.get() { self.march_now.first() } else { self.march_now.later() };
        let (cross, set) = if self.formula.is_some() {
            if k == 1
                && want != self.walk[0].0
                && let Some((_, p)) = self.sheets.iter().find(|(c, _)| *c == want)
            {
                return p;
            }
            (self.walk[0].0, &self.walk[0].1)
        } else {
            let (c, w) = self.walk.iter().find(|(c, _)| *c == want).unwrap_or(&self.walk[0]);
            (*c, w)
        };
        match k {
            0 => &set.eye,
            1 => self.ensure_walk_sheets(set, cross),
            2 => &set.lamp,
            _ => self.ensure_lazy(&set.moving_eye),
        }
    }

    pub fn first_round(&self, first: bool) {
        self.first.set(first);
    }

    pub fn picture_round(&self, n: u32) {
        self.parity.set(n);
    }

    pub(crate) fn set_round_flags(&self, flags: u32) {
        self.round_flags.set(flags);
    }

    pub fn formula_pass(&self) -> bool {
        self.formula.is_some()
    }

    /// Reserve a full short ray for each dispatch, including a possible interpreter retry.
    pub(crate) fn ao_work(&self) -> u64 {
        Ladder::AO_RAY * self.ao.len() as u64
    }

    pub fn most_pixels(&self) -> Option<u64> {
        self.formula.as_ref().map(|_| self.room.min(FORMULA_SLOTS))
    }

    /// Whether the pictures drawn from now on are moving ones: a ray a 2x2 quad for the lamp, the
    /// eye's rays and the clear walls' (where they need no formula) in singles (`MOVING_EYE`,
    /// `sheets_fast`), both formula walks limited to `MOVING_ROUNDS`. A set of rows alone; the
    /// pixels a later round lists are drawn in full, and exactly.
    pub fn set_moving(&self, moving: bool) {
        self.moving.set(moving);
    }

    /// A moving picture runs as many formula rounds as `used` has, and counts what it takes for the next (`Counts::rounds`). None: all.
    pub(crate) fn set_rounds(&self, used: Option<RoundsUsed>) {
        self.rounds.set(used);
    }

    /// A set of rows of a moving picture is drawn by its own passes, some of them formulas': `set_rounds` holds, and they are counted.
    pub(crate) fn counts_rounds(&self) -> bool {
        self.formula.is_some() && self.moving.get() && self.moving_ready()
    }

    /// A moving picture's clear walls and ghosts are traced for one pixel in each block of `1 << log` a side, the one `at`; the
    /// rest are given theirs (lit/veil_fill.wgsl). Only where `fill_ready`, till it is set again.
    pub fn set_coarse(&self, log: u32, at: (u32, u32)) {
        self.coarse.set(if log > 0 { log << 1 | at.0 << 3 | at.1 << 5 } else { 0 });
    }

    /// The shaders `set_coarse` wants are made: a moving picture's own, and those that fill in.
    pub fn fill_ready(&self) -> bool {
        let own = match self.split_now() {
            Some(s) => s.moving_ready(self.marches_left()),
            None => !self.sheet_formulas.get() && self.sheets_fast.as_ref().is_some_and(LazyPass::made),
        };
        own && self.moving.get() && self.moving_ready() && self.fill.iter().all(LazyPass::made)
    }

    /// Gives the pixels between those traced theirs.
    fn fill_between(&self, c: &mut wgpu::ComputePass) {
        if self.coarse.get() == 0 {
            return;
        }
        let run = |c: &mut wgpu::ComputePass, p: &Pass| {
            c.set_pipeline(&p.pipeline);
            c.set_bind_group(0, p.group.borrow().as_ref().expect("bound"), &[]);
        };
        run(c, self.ensure_lazy(&self.fill[1]));
        c.dispatch_workgroups(1, 1, 1);
        for pass in &self.fill[2..] {
            run(c, self.ensure_lazy(pass));
            c.dispatch_workgroups_indirect(&self.fargs, frame::F_SHEETS_ARGS);
        }
    }

    pub fn moving(&self) -> bool {
        self.moving.get()
    }

    pub fn set(&self, queue: &wgpu::Queue, s: &mut Scene, eye: [f64; 3], cam: &Cam, light: &Lit) {
        self.model_eye.set(None);
        self.set_view(queue, s, eye, cam, light);
    }

    /// The viewer calls `show` after each placement. Until then only a change
    /// of eye affects instance data. Resting samples jitter the directions alone.
    pub(crate) fn set_model(&self, queue: &wgpu::Queue, s: &mut Scene, eye: [f64; 3], cam: &Cam, light: &Lit) {
        self.set_view(queue, s, eye, cam, light);
        self.model_eye.set(Some(eye));
    }

    fn set_view(&self, queue: &wgpu::Queue, s: &mut Scene, eye: [f64; 3], cam: &Cam, light: &Lit) {
        self.round_flags.set(0);
        self.round(queue, Set::Rows { from: 0, rows: u32::MAX }, &Ladder::NONE);
        let mut pre = self.pre.borrow_mut();
        let (cam, grown) = pre.set(queue, eye, cam, light, self.moving.get(), s.inst.len(), self.room);
        if grown {
            pre.bind(&self.cam, &self.gbuf);
            self.bind_seeds(&self.device, &pre);
        }
        drop(pre);
        queue.write_buffer(&self.cam, 0, bytemuck::bytes_of(&cam));
        queue.write_buffer(&self.light, 0, bytemuck::bytes_of(light));
        if self.model_eye.get() == Some(eye) {
            return;
        }
        // Only the viewer can reuse a placement. Public set also updates the CPU copy.
        if self.model_eye.get().is_some()
            && let Some(update) = &self.eye_update
            && update.write(&self.device, queue, s, eye)
        {
            return;
        }
        s.set_eye(eye);
        queue.write_buffer(&self.inst, 0, bytemuck::cast_slice(&s.inst));
        if s.moving.is_some() && !s.moment.is_empty() {
            self.write_moment(queue, s.moment_at as usize, &s.moment);
        }
    }

    /// Set the hierarchical LOD angular threshold (radians; `0.0` disables proxy collapsing).
    pub fn set_lod_rad(&self, lod_rad: f32) {
        self.lod_rad.set(if lod_rad.is_finite() && lod_rad > 0.0 { lod_rad } else { 0.0 });
    }

    pub fn round(&self, queue: &wgpu::Queue, set: Set, ladder: &Ladder) {
        let head = match set {
            Set::Rows { from, rows } => [from, rows, 0, ladder.first],
            Set::Listed { from, n } => [from, 0, n, ladder.first],
        };
        let r = frame::Round {
            head,
            more: ladder.more,
            pool: ladder.pool,
            shares: ladder.shares,
            spare: [self.parity.get() | self.round_flags.get() | if self.film.get() { frame::ROUND_FILM } else { 0 } | self.coarse.get(), self.lod_rad.get().to_bits()],
        };
        queue.write_buffer(&self.round, 0, bytemuck::bytes_of(&r));
    }

    pub fn carry(&self, enc: &mut wgpu::CommandEncoder, n: u32) {
        let max_n = ((self.left.size().saturating_sub(LEFT_BYTES)) / 4).min(self.todo.size() / 4) as u32;
        let n = n.min(max_n);
        if n > 0 {
            enc.copy_buffer_to_buffer(&self.left, LEFT_BYTES, &self.todo, 0, n as u64 * 4);
        }
        enc.clear_buffer(&self.left, 0, Some(LEFT_BYTES));
    }

    pub fn next_submission(&self, enc: &mut wgpu::CommandEncoder) {
        enc.clear_buffer(&self.left, 4, Some(4));
        enc.clear_buffer(&self.left, 8, Some(4));
        enc.clear_buffer(&self.left, 16, Some(44 - 16));
        enc.clear_buffer(&self.left, 60, Some(LEFT_BYTES - 60));
    }

    /// The floor's map made again (ground.rs), laid over a model of bounds `lo`..`hi` whose floor
    /// is at `lo[2]`, from the scene as `set` last gave it (its eye, placements, cut and solid
    /// tree): false outside the studio, which has none. `reuse`: only bodies that move (`GpuInst::lo`)
    /// are anywhere they were not when it was made last.
    pub fn bake_ground<'a>(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        (lo, hi): ([f32; 3], [f32; 3]),
        reuse: bool,
        clock: &dyn Fn() -> Option<wgpu::ComputePassTimestampWrites<'a>>,
    ) -> bool {
        let Some((ground, cast)) = &self.ground else {
            return false;
        };
        ground.place(queue, lo, hi, reuse);
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("ground") });
        ground.bake(&mut enc, &cast.pipeline, cast.group.borrow().as_ref().expect("bound"), clock);
        queue.submit([enc.finish()]);
        true
    }

    pub fn final_unsure(&self, device: &wgpu::Device, queue: &wgpu::Queue, w: u32, h: u32) -> Result<[u32; 2], String> {
        let (x, y) = (w.div_ceil(8), h.div_ceil(8));
        let mut enc = device.create_command_encoder(&Default::default());
        {
            let unsure = self.ensure_lazy(&self.unsure);
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(&unsure.pipeline);
            pass.set_bind_group(0, unsure.group.borrow().as_ref().expect("bound"), &[]);
            pass.dispatch_workgroups(x, y, 1);
        }
        let bytes = u64::from(x) * u64::from(y) * 4;
        let dst = crate::readback::landing(device, bytes);
        enc.copy_buffer_to_buffer(&self.left, LEFT_BYTES, &dst, 0, bytes);
        crate::readback::try_fetch(device, queue, enc, &dst).map(|bytes| sum_unsure_groups(&bytes))
    }

    pub fn encode<'a>(
        &self,
        enc: &mut wgpu::CommandEncoder,
        w: u32,
        h: u32,
        light: &Lit,
        colour: bool,
        clock: &mut dyn FnMut(usize, bool, bool) -> Option<wgpu::ComputePassTimestampWrites<'a>>,
    ) {
        self.round_flags.set(0);
        enc.clear_buffer(&self.left, 0, Some(LEFT_BYTES));
        self.encode_set(enc, w, h, light, colour, Set::Rows { from: 0, rows: h }, clock);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn encode_set<'a>(
        &self,
        enc: &mut wgpu::CommandEncoder,
        w: u32,
        h: u32,
        light: &Lit,
        colour: bool,
        pixels: Set,
        clock: &mut dyn FnMut(usize, bool, bool) -> Option<wgpu::ComputePassTimestampWrites<'a>>,
    ) {
        self.encode_stage(enc, w, h, light, colour, pixels, Stage::All, clock);
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode_stage<'a>(
        &self,
        enc: &mut wgpu::CommandEncoder,
        w: u32,
        h: u32,
        light: &Lit,
        colour: bool,
        pixels: Set,
        stage: Stage,
        clock: &mut dyn FnMut(usize, bool, bool) -> Option<wgpu::ComputePassTimestampWrites<'a>>,
    ) {
        // pixel_of addresses each list of 64 as an 8x8 tile, even when
        // AO and shade cover it with two 8x4 workgroups.
        let (w8, rows) = match pixels {
            Set::Rows { from, rows } => (w.div_ceil(8), rows.min(h.saturating_sub(from))),
            Set::Listed { n, .. } => (n.div_ceil(64), 8),
        };
        let h8 = rows.div_ceil(8);
        let h4 = rows.div_ceil(frame::PIXEL_LANES / 8);
        fn set(c: &mut wgpu::ComputePass, p: &Pass) {
            c.set_pipeline(&p.pipeline);
            c.set_bind_group(0, p.group.borrow().as_ref().expect("bound"), &[]);
        }
        let ao = light.flags & shots::AO != 0 && light.sample != 0 && light.solid != u32::MAX;
        if stage == Stage::Shade {
            if colour {
                let mut c = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some(PASS_NAMES[3]), timestamp_writes: clock(3, true, true) });
                set(&mut c, &self.shade[usize::from(ao)]);
                c.dispatch_workgroups(w8, h4, 1);
            }
            return;
        }
        self.pre.borrow_mut().encode(enc, &self.cam, pixels, clock);
        let split = std::env::var_os("WFH_FORMULA_SPLIT").is_some();
        // (A moving picture's: its rows a ray a 2x2 quad for the lamp.)
        let fast = match pixels {
            Set::Rows { from, rows } if self.moving.get() && self.moving_ready() => Some((w.div_ceil(2).div_ceil(8), rows.min(h.saturating_sub(from)).div_ceil(2).div_ceil(8))),
            _ => None,
        };
        let rounds = |enc: &mut wgpu::CommandEncoder, lamp: bool, clock: &mut dyn FnMut(usize, bool, bool) -> Option<wgpu::ComputePassTimestampWrites<'a>>| {
            let Some(f) = self.formula.as_ref() else {
                return;
            };
            let counted = self.rounds.get().filter(|_| fast.is_some());
            let n = if fast.is_some() { f.rounds.min(counted.map_or(MOVING_ROUNDS, |c| c.most[usize::from(lamp)])) } else { f.rounds };
            let stages: Vec<&Marches> = formula_stages(self.march_now).iter().map(|k| f.marches.iter().find(|m| m.stage == *k).expect("made")).collect();
            let mut steps: Vec<(usize, &Pass, Option<u64>)> = Vec::new();
            for r in 0..n {
                match &stages[0].bin {
                    // (Each group's boxes alone, binned by group: lit/formula_walk.wgsl `fbin_box`.)
                    Some([count, scatter]) => {
                        steps.push((F_BETWEEN, &f.plan[6], None));
                        steps.push((F_MARCH, count, Some(frame::F_BIN_ARGS)));
                        steps.push((F_BETWEEN, &f.plan[7], None));
                        steps.push((F_MARCH, scatter, Some(frame::F_BIN_ARGS)));
                        for (g, p) in stages[0].passes.iter().enumerate() {
                            steps.push((F_MARCH, p, Some(frame::F_GROUP_ARGS + 16 * g as u64)));
                        }
                    }
                    None => {
                        steps.push((F_BETWEEN, &f.plan[0], None));
                        for p in &stages[0].passes {
                            steps.push((F_MARCH, p, Some(frame::F_MARCH_ARGS)));
                        }
                    }
                }
                if let Some(proof) = stages.get(1) {
                    steps.push((F_BETWEEN, &f.plan[1], None));
                    for p in &proof.passes {
                        steps.push((F_PROOF, p, Some(frame::F_PROOF_ARGS)));
                    }
                }
                steps.push((F_BETWEEN, &f.plan[5], Some(frame::F_SETTLE_ARGS)));
                // Lamp jobs return from settle before it can request a normal.
                if !lamp {
                    for p in &f.normals {
                        steps.push((F_BETWEEN, p, Some(frame::F_SETTLE_ARGS)));
                    }
                }
                steps.push((F_BETWEEN, &f.plan[2], None));
                steps.push((F_WALK, if r + 1 < n { &f.again[usize::from(lamp)] } else { &f.plan[3 + usize::from(lamp)] }, Some(frame::F_WALK_ARGS)));
            }
            let run = |c: &mut wgpu::ComputePass, p: &Pass, at: Option<u64>| {
                set(c, p);
                match at {
                    Some(o) => c.dispatch_workgroups_indirect(&self.fargs, o),
                    None => c.dispatch_workgroups(1, 1, 1),
                }
            };
            if split {
                for (k, p, at) in steps {
                    let mut c = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some(PASS_NAMES[k]), timestamp_writes: clock(k, true, true) });
                    run(&mut c, p, at);
                }
            } else {
                let k = 4 + usize::from(lamp);
                let mut c = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some(PASS_NAMES[k]), timestamp_writes: clock(k, true, true) });
                for (_, p, at) in steps {
                    run(&mut c, p, at);
                }
            }
            // (Into the words of `left` that a ray's work is counted in where that is asked: common.wgsl `count_work`.)
            if counted.is_some() {
                enc.copy_buffer_to_buffer(&self.fatom, 4 * frame::F_USED, &self.left, 4 + 4 * u64::from(lamp), 4);
            }
        };
        let sheets = light.flags & CLEAR != 0 && light.clear != looks::NO_TREE;
        for (p, name) in PASS_NAMES.into_iter().enumerate().take(if colour { FRAME_PASSES } else { 2 }) {
            if self.formula.is_some() && (p == 0 || p == 2) {
                enc.clear_buffer(&self.fatom, 0, Some(frame::FORMULA_CTL_BYTES));
            }
            if p == 3 && ao {
                let mut c = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some(PASS_NAMES[AO_PASS]), timestamp_writes: clock(AO_PASS, true, true) });
                for pass in &self.ao {
                    set(&mut c, pass);
                    c.dispatch_workgroups(w8, h4, 1);
                }
            }
            if p == 3 && stage == Stage::Trace {
                continue;
            }
            let mut c = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some(name), timestamp_writes: clock(p, true, true) });
            match p {
                0 => {
                    set(&mut c, self.pick(if fast.is_some() { MOVING_EYE } else { 0 }));
                    c.dispatch_workgroups(w8, h8, 1);
                    drop(c);
                    rounds(enc, false, clock);
                }
                1 if sheets && let Some(split) = self.split_now() => {
                    let run = |c: &mut wgpu::ComputePass, p: &LazyPass, at: Option<u64>| {
                        set(c, self.ensure_lazy(p));
                        match at {
                            Some(at) => c.dispatch_workgroups_indirect(&self.fargs, at),
                            None => c.dispatch_workgroups(1, 1, 1),
                        }
                    };
                    let k = match pixels {
                        Set::Rows { .. } => {
                            let k = usize::from(fast.is_some() && split.moving_ready(self.marches_left()));
                            run(&mut c, if self.coarse.get() == 0 { &split.plan[0] } else { &self.fill[0] }, None);
                            run(&mut c, &split.tiles[k], Some(frame::F_SHEETS_ARGS));
                            k
                        }
                        Set::Listed { .. } => {
                            set(&mut c, self.ensure_lazy(&split.listed));
                            c.dispatch_workgroups(w8, h8, 1);
                            0
                        }
                    };
                    if self.marches_left() && (k == 1 || !self.film.get()) {
                        run(&mut c, &split.plan[1], None);
                        run(&mut c, &split.left[k], Some(frame::F_PAINT_ARGS));
                    }
                    self.fill_between(&mut c);
                }
                1 if sheets => {
                    let lean = !self.sheet_formulas.get();
                    let pass = match self.sheets_fast.as_ref().filter(|p| fast.is_some() && lean && (self.clear || p.made())) {
                        Some(moving) => self.ensure_lazy(moving),
                        None => self.lean_sheets.as_ref().filter(|_| lean).unwrap_or_else(|| self.pick(1)),
                    };
                    match pixels {
                        // (A set of rows: a group a tile the eye's pass listed, and no other.)
                        Set::Rows { .. } => {
                            set(&mut c, if self.coarse.get() == 0 { &self.plan_sheets } else { self.ensure_lazy(&self.fill[0]) });
                            c.dispatch_workgroups(1, 1, 1);
                            set(&mut c, pass);
                            c.dispatch_workgroups_indirect(&self.fargs, frame::F_SHEETS_ARGS);
                            self.fill_between(&mut c);
                        }
                        Set::Listed { .. } => {
                            let listed = pass.listed.as_ref().map_or(pass, |l| self.ensure_lazy(l));
                            set(&mut c, listed);
                            let gx = if self.spill_wg > 0 && !lean { w8.min(self.spill_wg) } else { w8 };
                            c.dispatch_workgroups(gx, h8, 1);
                        }
                    }
                }
                1 => {}
                2 => {
                    let (lamp, (x, y)) = match fast {
                        Some(xy) => (self.ensure_lazy(&self.lamp_fast), xy),
                        None => (self.pick(2), (w8, h8)),
                    };
                    set(&mut c, lamp);
                    c.dispatch_workgroups(x, y, 1);
                    drop(c);
                    rounds(enc, true, clock);
                }
                _ => {
                    set(&mut c, &self.shade[usize::from(ao)]);
                    c.dispatch_workgroups(w8, h4, 1);
                }
            }
        }
    }
}

impl Counts {
    pub fn of(b: &[u8]) -> Counts {
        let w = |k: usize| u32::from_le_bytes(b[4 * k..4 * k + 4].try_into().unwrap());
        Counts {
            left: w(0),
            beyond: w(3),
            unsure: [w(11), w(12)],
            deferred: w(13),
            proving: w(14),
            charged: (16..16 + 64).map(|k| w(k) as u64).sum(),
            shade_deferred: w(4) != 0,
            sheets_left: w(15),
            rounds: [w(1), w(2)].map(|n| n & 0xff),
        }
    }
}

pub(super) fn sum_unsure_groups(bytes: &[u8]) -> [u32; 2] {
    bytes.as_chunks::<4>().0.iter().fold([0, 0], |[eye, lamp], group| {
        let word = u32::from_le_bytes(*group);
        [eye + (word & 0xffff), lamp + (word >> 16)]
    })
}
