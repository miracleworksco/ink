//! Drawing a frame: the picture (whole, or the first band of a resting one), then what is shown
//! over it (arrows, simulation overlays, the corner's readout).

use super::pace::{
    ALL_GHOSTS, BESIDE_MS, LEAST, LOOK_EVERY, MOST_MS, SPARE, at_this_place, measured_step, no_look, resting_samples, resting_share, share_within, stepped, traced, with_ghosts,
};
use super::{Drawn, Frame, Look, Owner, PendingFrame, Picture, Placed, RestingFrame, SHEETS, Show, Viewer};
use crate::viewer::draw::{Drew, Model, Shift, jitter};
use crate::viewer::nav::{Lens, Pose};
use crate::viewer::shade::{Axes, Keep, Shade, over};
use std::time::Instant;

/// What an error says first, each file by its name alone: a line of the window's is short (readout.rs `MOST`).
fn in_a_line(why: &str) -> String {
    why.lines().next().unwrap_or("").split(' ').map(|word| word.rsplit(['/', '\\']).next().unwrap_or(word)).collect::<Vec<_>>().join(" ")
}

const BACKGROUND: wgpu::LoadOp<wgpu::Color> = wgpu::LoadOp::Clear(wgpu::Color { r: 0.3, g: 0.33, b: 0.38, a: 1.0 });

fn axes(p: &Pose) -> Axes {
    let (r, u, f) = p.axes();
    [p.eye, r, u, f]
}

impl Viewer {
    fn submit(&mut self, enc: wgpu::CommandEncoder) -> Result<(), String> {
        let submitted = self.gpu.queue.submit([enc.finish()]);
        if !self.snapshot_nowait {
            self.gpu.wait_for(Some(submitted))?;
        }
        Ok(())
    }

    fn trial(&mut self, model: &mut Model, pose: &Pose, lens: &Lens, w: u32, h: u32, look: Look) -> Result<f64, String> {
        let gpu = self.gpu.clone();
        model.look(&gpu, &self.clock, pose, lens, (w, h), look, Shift::default());
        let d = model.draw(&gpu, w, h, look, &mut self.clock, self.work)?;
        Ok(d.gpu_ms.unwrap_or(d.wall_ms))
    }

    fn moving_share(&mut self, full_ms: f64, look_ms: f64, steady: bool) -> f64 {
        // Reserve time for periodic trials even between them. Only steady motion can
        // keep using the previous frame's timing without another trial.
        let trial_ms = if steady && self.sized_by.is_some() { 0.0 } else { look_ms };
        let budget = (self.moving_ms - trial_ms - self.beside_ms()).max(1.0);
        self.step = match self.moving_was {
            Some((share, ms, look)) if share == self.step => {
                // Playback bakes the floor before the timed passes. If the queue missed the
                // deadline, leave headroom without changing the costs compared by the ceiling.
                let budget = if self.runs() && self.moving_missed && ms < budget { budget * SPARE } else { budget };
                let ms = at_this_place(ms, look, look_ms);
                let to = measured_step(self.step, ms, budget, &mut self.ceiling);
                // (Else it would be tried for good, one picture of every so many several times as long.)
                if self.filling && share == ALL_GHOSTS.0 && to > share && ms * ALL_GHOSTS.1 > budget { share } else { to }
            }
            _ => stepped(self.step, full_ms, budget),
        };
        self.step
    }

    /// What a frame needs beside its picture's GPU passes, ms: the floor's map is made while the
    /// picture's passes are written, so the longer of the two.
    pub(super) fn beside_ms(&self) -> f64 {
        BESIDE_MS.max(self.cpu_ms.max(self.floor_ms) + 1.0)
    }

    pub(super) fn remember_timing(&mut self, f: &Frame, sized_by: Option<f64>, missed: bool) {
        // (By the pixels its ghosts were traced for, where those are nearly all of it.)
        let share = if f.film > 0 { f64::from(f.w) / f64::from(self.full().0) / f64::from(1 << f.film) } else { f.share };
        self.full_ms = Some(f.ms() / (share * share));
        if let Some(look) = f.look_ms.or(sized_by) {
            self.per_look = Some(f.ms() / (share * share) / look.max(1e-3));
            if f.moving {
                self.moving_was = Some((f.share, f.ms(), look));
                self.moving_missed = missed;
            }
        }
        if !f.moving {
            self.moving_was = None;
        }
    }

    pub fn frame(&mut self, target: &wgpu::TextureView) -> Result<Option<Frame>, String> {
        self.finish_pending(true).and_then(|_| self.render_frame(target, false, true)).inspect_err(|why| self.frame_failed(why))
    }

    pub(super) fn render_frame(&mut self, target: &wgpu::TextureView, defer: bool, preview: bool) -> Result<Option<Frame>, String> {
        let gpu = self.gpu.clone();
        crate::readback::gpu_errors(&gpu.device, || {
            gpu.check_alive()?;
            let _within = gpu.keeper.enter();
            self.poll();
            if self.dirty || !self.still() {
                self.cancel_resting();
            }
            if !defer && self.cancelled_band.is_some() {
                self.finish_pending(true)?;
            }
            if let Some(resting) = self.resting_frame.take() {
                let mut model = self.model.take().unwrap();
                let result = self.continue_resting(&mut model, target, resting, !defer);
                self.model = Some(model);
                return result;
            }
            if self.can_show_again() && !self.wants_draw() {
                self.show_again(target)?;
                return Ok(None);
            }
            let mut model = self.model.take();
            let result = self.render_picture(model.as_mut(), target, defer, preview);
            self.model = model;
            result
        })
    }

    fn render_picture(&mut self, mut model: Option<&mut Model>, target: &wgpu::TextureView, defer: bool, preview: bool) -> Result<Option<Frame>, String> {
        let began = Instant::now();
        let gpu = self.gpu.clone();
        let (fw, fh) = self.full();
        let buffers_changed = if let Some(model) = model.as_deref_mut() {
            model.passes.resize(&gpu.device, &gpu.queue, fw as u64 * fh as u64).map_err(|e| format!("{}: {e}", gpu.name()))?
        } else {
            false
        };
        self.dirty = false;
        let mut picture = None;
        let mut drew = None;
        if let (Some(nav), Some(model)) = (&self.nav, model.as_deref_mut()) {
            let (pose, lens, moving) = (nav.pose, nav.lens, !self.still());
            let look = self.look(moving);
            // (Its trial too: a moving picture's cost is that of its own passes.)
            model.passes.set_moving(moving && look != Look::Plain);
            model.passes.set_coarse(0, (0, 0));
            let strung = model.rods_moved();
            let moment = model.at_time(&gpu, self.time, moving);
            let parts_moved = strung || moment.is_some_and(|m| m.2);
            // (A sample of a film is not one of the picture without it.)
            let again = !model.passes.settle_film()
                && !buffers_changed
                && self.samples > 0
                && self.samples < self.rest_samples
                && !moving
                && !self.leapt
                && !self.sought
                && !parts_moved
                && self.drawn.is_some_and(|d| !d.moving && d.pose == pose && d.lens == lens && d.look == look && d.share == 1.0);
            let (leapt, sought) = (self.leapt, self.sought);
            let size = |share: f64| (((fw as f64 * share).round() as u32).max(1), ((fh as f64 * share).round() as u32).max(1));
            let (mut look_ms, mut share) = (None, if moving { self.full_ms.map_or(1.0, |ms| share_within(ms, self.still_ms)) } else { 1.0 });
            let mut rest_estimate = None;
            let reusable = !self.sought
                && self.last.is_some_and(|f| {
                    f.moving && f.gpu_ms.is_some() && f.rounds == 1 && f.unfinished == 0 && f.unsure == [0, 0] && model.single_round(f.w, f.h, look, self.work).is_some()
                });
            let can_pipeline = defer && reusable;
            // During playback the last complete GPU frame already tells us to shrink
            // after an overrun. A second sizing draw would only delay the frame.
            let steady = reusable && self.moving_was.is_some_and(|(_, ms, _)| self.runs() || (model.has_fitted_geometry() && ms <= self.moving_ms));
            let reuse = self.look_was.filter(|_| {
                moving
                    && !self.leapt
                    && !self.sought
                    && (!parts_moved || (self.runs() && reusable))
                    && (steady || no_look(self.moving_was, self.moving_ms, self.since_look, LOOK_EVERY))
                    && self.drawn.is_some_and(|d| d.moving && d.look == look)
            });
            let reuse = reuse.or(self.look_was.filter(|_| self.snapshot_nowait));
            self.sized_by = None;
            let new_view = leapt || self.sought || parts_moved || self.drawn.is_none_or(|d| d.pose != pose || d.look != look);
            if leapt {
                (self.per_look, self.moving_was, self.ceiling) = (None, None, None);
            }
            if new_view && (moving || preview) && !(self.snapshot_nowait && reuse.is_none()) {
                let (w, h) = size(LEAST);
                let ms = match reuse {
                    Some(ms) => {
                        self.since_look = self.since_look.saturating_add(1);
                        self.sized_by = Some(ms);
                        ms
                    }
                    None => {
                        self.since_look = 0;
                        let ms = self.trial(model, &pose, &lens, w, h, look)?;
                        self.look_was = Some(ms);
                        ms
                    }
                };
                let pixels = (fw as f64 * fh as f64) / (w as f64 * h as f64);
                if moving {
                    share = share_within(ms * pixels, MOST_MS);
                    if let Some(per) = self.per_look {
                        share = share.min(self.moving_share(ms * per, ms, steady));
                    }
                } else {
                    rest_estimate = Some((ms * pixels, self.per_look.map(|per| ms * per)));
                }
                look_ms = reuse.is_none().then_some(ms);
            }
            (self.leapt, self.sought) = (false, false);
            if leapt || sought || self.in_snapshot || self.drawn.is_none_or(|d| d.look != look) {
                model.run_all_rounds();
            }
            if !moving {
                self.step = 1.0;
                let prev_share = if preview && !new_view { self.drawn.filter(|d| !d.moving).map(|d| d.share) } else { None };
                share = resting_share(rest_estimate, prev_share, self.still_ms);
            }
            if moving {
                share = share.min(self.moving_share_most);
            }
            self.samples = if again { self.samples + 1 } else { u32::from(!moving && share == 1.0) };
            let queue_only = (can_pipeline && self.clock.set().is_some() && look_ms.is_none()) || (self.snapshot_nowait && moving);
            // Ghosts are most of what such a picture costs, and a faint film: traced coarser than the solid parts are drawn. In one
            // submission alone, as what is filled in is of the whole picture.
            let dear = self.last.is_some_and(|f| f.passes[SHEETS] > if self.filling { 0.25 } else { 0.5 } * f.passes.iter().sum::<f64>());
            let unfilled = std::mem::take(&mut self.unfilled);
            let fills = !unfilled && moving && look != Look::Plain && !self.in_snapshot && dear && model.ghosts_alone_clear() && model.passes.fill_ready();
            self.filling = fills;
            let (solid, film) = Some(with_ghosts(share))
                .filter(|&(solid, _)| {
                    let (w, h) = size(solid);
                    fills && w.min(h) >= 64 && (queue_only || !self.overlay) && model.single_round(w, h, look, self.work).is_some()
                })
                .unwrap_or((share, 0));
            let (w, h) = size(solid);
            let coarse = moving && look != Look::Plain && (w < fw || h < fh);
            let shift = if coarse {
                self.coarse += 1;
                Shift { sample: 0, jitter: jitter(2 + self.coarse % 32), ao: false }
            } else {
                Shift { sample: self.samples, jitter: jitter(self.samples), ao: self.ao }
            };
            model.passes.set_coarse(film, traced(film, self.coarse));
            let window_pixels = self.size.0 as u64 * self.size.1 as u64;
            // Parts moved since the picture kept: each pixel is carried back by its body's motion.
            let placed = model.placements();
            let carried = |before: &Option<Placed>| !parts_moved || (!sought && before.as_ref().zip(placed).is_some_and(|(b, n)| b.len() == n.len()));
            let keep = match &self.kept {
                _ if !coarse || !Shade::can_keep(&gpu.device, window_pixels) => Keep::Nothing,
                Some((p, l, k, before)) if !leapt && *k == look && *l == lens && carried(before) => Keep::Before(axes(p)),
                _ => Keep::Remember,
            };
            let motion = match &self.kept {
                Some((p, .., Some(before))) if parts_moved && matches!(keep, Keep::Before(_)) => Some(model.rigid_motion(before, p.eye, pose.eye)),
                _ => None,
            };
            self.shade.set_motion(&gpu.device, &gpu.queue, motion.as_deref());
            self.kept = (keep != Keep::Nothing).then(|| (pose, lens, look, placed.map(<[_]>::to_vec)));
            let history_pixels = if keep != Keep::Nothing { window_pixels } else { 0 };
            self.shade.bind(&gpu.device, [&model.passes.cam, &model.passes.gbuf, &model.passes.veil, &model.passes.image], history_pixels, buffers_changed);
            self.arrows.bind(&gpu.device, &model.passes.cam, &model.passes.gbuf, buffers_changed);
            self.sim_overlays.sync_and_bind(&gpu.device, &gpu.queue, &model.passes.cam, &model.passes.light, &model.passes.gbuf, &model.passes.veil, buffers_changed);
            if !self.sim_overlays.vectors().is_empty() {
                self.sync_combined_arrows();
            }
            let shown_jitter = if coarse { shift.jitter } else { (0.0, 0.0) };
            let shown = (axes(&pose), lens.scale, shown_jitter, model.floor_z(), keep);
            model.look(&gpu, &self.clock, &pose, &lens, (w, h), look, shift);
            let drawn = Drawn { pose, lens, w, h, share, look, moving };
            let mut f = Frame {
                look_ms,
                w,
                h,
                share,
                film,
                look,
                moving,
                sample: self.samples,
                moment: moment.map(|m| (m.0, m.1)),
                clock_s: (began - self.born).as_secs_f64(),
                march: model.passes.march(),
                prep: model.passes.preparing().map(|(_, n, of)| (n, of)),
                ..Default::default()
            };
            if moving
                && (queue_only || !self.overlay)
                && let Some(ladder) = model.single_round(w, h, look, self.work)
            {
                let start = Instant::now();
                let before = (start - began).as_secs_f64() * 1e3;
                let mut enc = gpu.device.create_command_encoder(&Default::default());
                self.show_was = (!coarse).then_some((axes(&pose), lens.scale, model.floor_z()));
                model.encode_single(&gpu, &mut enc, &self.clock, (w, h), look, ladder);
                self.encode_target(&mut enc, target, Some((f, shown)), queue_only, true);
                gpu.queue.submit([enc.finish()]);
                // (A trial of its size, or room made for it, is not what the next takes.)
                if look_ms.is_none() && !leapt {
                    let ms = before + start.elapsed().as_secs_f64() * 1e3;
                    self.cpu_ms += 0.2 * (ms.min(0.5 * self.moving_ms) - self.cpu_ms);
                }
                self.reshow = false;
                let read = self.clock.start_read(&gpu, Some(&model.passes))?.ok_or("GPU frame counters were not requested")?;
                f.all_ms = began.elapsed().as_secs_f64() * 1e3;
                let owner = if self.snapshot_nowait { Owner::Snapshot } else { Owner::Live };
                let pending = PendingFrame { read, frame: f, start, sized_by: self.sized_by, deferred: queue_only, missed: false, owner };
                if queue_only {
                    self.pending_frame = Some(pending);
                    self.drawn = Some(drawn);
                    return Ok(None);
                }
                let (bytes, at) = pending.read.wait(&gpu.device)?;
                gpu.check_alive()?;
                let (mut finished, counts) = self.single_frame(&pending, &bytes, at)?;
                finished.unfinished += u32::from(model.cut_short(counts));
                model.note_single_round(w, h, counts);
                model.note_band_time(w.saturating_mul(h), finished.ms());
                if finished.unfinished == 0 && finished.unsure == [0, 0] {
                    finished.all_ms = began.elapsed().as_secs_f64() * 1e3;
                    self.remember_single(finished, &pending);
                    self.drawn = Some(drawn);
                    return Ok(Some(finished));
                }
                if keep != Keep::Nothing {
                    self.shade.discard_last();
                }
                if film > 0 {
                    // (In as many rounds as it takes, its ghosts traced for each pixel: of the size that is worth.)
                    self.unfilled = true;
                    return self.render_picture(Some(model), target, defer, preview);
                }
            }
            let next = Picture { frame: f, show: shown, drawn, began, again, progressive: false };
            if defer && !moving {
                let mut draw = model.begin_draw(w, h, look, self.work);
                let one_band = draw.one_band();
                let pending = Some(model.start_band(&gpu, &self.clock, look, &mut draw)?);
                let mut resting = RestingFrame { picture: next, draw, pending };
                if !again {
                    self.drawn = None;
                }
                self.show_was = None;
                if one_band && !self.snapshot_nowait {
                    resting.finish_band(&gpu, &mut self.clock, model, true)?;
                    if resting.draw.done() {
                        return self.continue_resting(model, target, resting, false);
                    }
                }
                resting.picture.progressive = true;
                self.resting_frame = Some(resting);
                return Ok(None);
            }
            drew = Some(model.draw(&gpu, w, h, look, &mut self.clock, self.work)?);
            picture = Some(next);
        }
        self.finish_picture(model, target, began, picture, drew)
    }

    fn continue_resting(&mut self, model: &mut Model, target: &wgpu::TextureView, mut resting: RestingFrame, wait: bool) -> Result<Option<Frame>, String> {
        let gpu = self.gpu.clone();
        loop {
            resting.finish_band(&gpu, &mut self.clock, model, wait)?;
            if resting.draw.done() {
                let drew = resting.draw.finish(model, &gpu)?;
                return self.finish_picture(Some(model), target, resting.picture.began, Some(resting.picture), Some(drew));
            }
            if resting.pending.is_none() {
                resting.pending = Some(model.start_band(&gpu, &self.clock, resting.picture.drawn.look, &mut resting.draw)?);
            }
            if !wait {
                self.resting_frame = Some(resting);
                return Ok(None);
            }
        }
    }

    fn finish_picture(
        &mut self,
        model: Option<&mut Model>,
        target: &wgpu::TextureView,
        began: Instant,
        picture: Option<Picture>,
        drew: Option<Drew>,
    ) -> Result<Option<Frame>, String> {
        let gpu = self.gpu.clone();
        let mut enc = gpu.device.create_command_encoder(&Default::default());
        let (mut frame, show, progressive) = if let Some(Picture { frame, show, drawn, again, progressive, .. }) = picture {
            let d = drew.as_ref().unwrap();
            if !frame.moving && !again && (d.gpu_ms.is_some() || !progressive) {
                let sample_ms = if self.in_snapshot { 0.0 } else { d.gpu_ms.unwrap_or(d.wall_ms) };
                self.rest_samples = resting_samples(frame.share, frame.look, sample_ms, self.samples_most);
            }
            self.drawn = Some(drawn);
            let (now, scale, _, floor, _) = show;
            self.show_was = (!(drawn.moving && drawn.look != Look::Plain && (drawn.w, drawn.h) != self.full())).then_some((now, scale, floor));
            (Some(frame), Some(show), progressive)
        } else {
            (None, None, false)
        };
        self.reshow = false;
        self.encode_target(&mut enc, target, frame.zip(show), false, !self.snapshot_nowait);
        let t_show = Instant::now();
        let submitted = gpu.queue.submit([enc.finish()]);
        let (show_ms, wall_ms) = if self.snapshot_nowait {
            self.clock.finish_read(&gpu, &[], 0.0);
            (None, t_show.elapsed().as_secs_f64() * 1e3)
        } else {
            self.clock.read_round(&gpu, t_show, submitted)?
        };
        if drew.as_ref().is_some_and(|d| d.left > 0) {
            self.kept = None;
        }
        if let (Some(f), Some(d)) = (&mut frame, &drew) {
            f.wall_ms = d.wall_ms + wall_ms;
            f.gpu_ms = d.gpu_ms.map(|a| a + show_ms.unwrap_or(0.0));
            f.add_passes(d.passes.iter().chain(&self.clock.each));
            (f.submissions, f.longest_ms, f.rounds, f.unfinished, f.unsure) = (d.submissions + 1, d.longest_ms, d.rounds, d.left, d.unsure);
            (f.deferred, f.march, f.proving) = (d.deferred, model.as_deref().and_then(|m| m.passes.march()), d.proving);
            f.clock_s = (began - self.born).as_secs_f64();
            f.prep = model.as_deref().and_then(|m| m.passes.preparing()).map(|(_, n, of)| (n, of));
            if f.gpu_ms.is_some() || !progressive {
                self.remember_timing(f, self.sized_by, false);
            } else if !f.moving {
                self.moving_was = None;
            }
            if !f.moving || self.said_ms.is_none_or(|(_, at)| at.elapsed().as_secs_f64() > 0.25) {
                self.said_ms = Some((f.ms(), Instant::now()));
            }
            if self.overlay {
                let mut enc = gpu.device.create_command_encoder(&Default::default());
                self.draw_corner(&mut over(&mut enc, target, "the corner", wgpu::LoadOp::Load, None), f, self.said_ms.map_or(f.ms(), |s| s.0));
                self.submit(enc)?;
            }
            f.all_ms = began.elapsed().as_secs_f64() * 1e3;
            self.last = Some(*f);
        }
        Ok(frame)
    }

    fn encode_target(&mut self, enc: &mut wgpu::CommandEncoder, target: &wgpu::TextureView, picture: Option<(Frame, Show)>, overlay: bool, timed: bool) {
        let stamps = picture.filter(|_| timed && self.gpu.render_pass_timestamps()).and_then(|_| self.clock.pass("show"));
        let stamps = stamps.zip(self.clock.set()).map(|((a, b), q)| wgpu::RenderPassTimestampWrites {
            query_set: q,
            beginning_of_pass_write_index: Some(a),
            end_of_pass_write_index: Some(b),
        });
        let mut pass = over(enc, target, "show", BACKGROUND, stamps);
        if let Some((f, (now, scale, jitter, floor, keep))) = picture {
            self.shade.draw(&self.gpu.queue, &mut pass, self.size, f.look != Look::Plain, now, scale, jitter, floor, keep);
            let seen_jitter = self.model.as_ref().map_or((0.0, 0.0), |m| m.jitter);
            let dark_studio = self.studio == crate::lit::studio::StudioPreset::Dark;
            let has_3d = self.arrows.shown() || self.sim_overlays.has_polylines();
            if self.sim_overlays.has_surface_pass() {
                // Draw scalar before 3D arrows/polylines, and defer witnesses until after 3D geometry so tubes never chop reticles.
                self.sim_overlays.draw_surface(&self.gpu.queue, &mut pass, self.size, seen_jitter, dark_studio, !has_3d);
            }
            if has_3d {
                drop(pass);
                if self.arrows.shown()
                    && let Some(why) = self.arrows.draw(&self.gpu.device, &self.gpu.queue, enc, target, self.size, now, scale, seen_jitter)
                {
                    self.warnings.push(format!("the arrows were not drawn: {why}"));
                }
                if self.sim_overlays.has_polylines() {
                    let t_s = self.born.elapsed().as_secs_f64();
                    self.sim_overlays.draw_polylines(&self.gpu.device, &self.gpu.queue, enc, target, self.size, now, scale, seen_jitter, t_s);
                }
                if !(self.sim_overlays.has_witnesses() || self.sim_overlays.has_colorbar() || (overlay && self.overlay)) {
                    return;
                }
                pass = over(enc, target, "the corner", wgpu::LoadOp::Load, None);
                if self.sim_overlays.has_witnesses() {
                    self.sim_overlays.draw_witnesses(&self.gpu.queue, &mut pass, self.size, seen_jitter, dark_studio);
                }
            }
            if self.sim_overlays.has_colorbar() {
                self.sim_overlays.draw_colorbar(&self.gpu.device, &self.gpu.queue, &mut pass, self.size, self.dpi, dark_studio);
            }
            if overlay && self.overlay {
                let ms = self.said_ms.or_else(|| self.last.map(|f| (f.ms(), Instant::now()))).map_or(0.0, |s| s.0);
                self.draw_corner(&mut pass, &f, ms);
            }
        } else if self.overlay {
            let dot = (2.0 * self.dpi).round() as u32;
            match &self.stale {
                Some(why) if !self.loading => {
                    self.readout.draw(&self.gpu.queue, &mut pass, &format!("{} would not open", self.name), dot);
                    self.pick_readout.draw(&self.gpu.queue, &mut pass, &in_a_line(why), dot);
                }
                _ => self.readout.draw(&self.gpu.queue, &mut pass, &if self.loading { format!("loading {}", self.name) } else { String::new() }, dot),
            }
        }
    }

    fn draw_corner(&mut self, pass: &mut wgpu::RenderPass, f: &Frame, ms: f64) {
        let stale = if self.stale.is_some() { "edit failed  " } else { "" };
        let corner = format!("{stale}{}{}  {}  {}", self.name, self.said_guess(), self.say(f, ms), f.look.name());
        self.said_prep = f.prep;
        let dot = (2.0 * self.dpi).round() as u32;
        self.readout.draw(&self.gpu.queue, pass, &corner, dot);
        if let Some(p) = &self.picked {
            self.pick_readout.draw(&self.gpu.queue, pass, &p.say(), dot);
        }
    }

    pub(super) fn show_again(&mut self, target: &wgpu::TextureView) -> Result<(), String> {
        let (Some(mut f), Some((now, scale, floor))) = (self.last, self.show_was) else { return Ok(()) };
        self.reshow = false;
        self.sync_sim_overlays();
        f.prep = self.preparing().map(|(_, n, of)| (n, of));
        self.said_prep = f.prep;
        let mut enc = self.gpu.device.create_command_encoder(&Default::default());
        self.encode_target(&mut enc, target, Some((f, (now, scale, (0.0, 0.0), floor, Keep::Nothing))), true, false);
        self.submit(enc)
    }

    /// Where there is no model to show, why.
    fn said_unread(&self) -> Option<String> {
        self.stale.as_ref().map(|why| format!("{} would not open: {}", self.name, why.lines().next().unwrap_or("")))
    }

    fn said_guess(&self) -> String {
        let why = self.provisional.or(self.estimated.map(|of_before| if of_before { "strands estimated, settling" } else { "strands estimated" }));
        why.map_or_else(String::new, |why| format!("  {why}"))
    }

    fn say(&self, f: &Frame, ms: f64) -> String {
        let mut s = format!("{ms:.1} ms  {}x{}", f.w, f.h);
        if let Some((_, t)) = f.moment {
            s += &format!("  t {t:.2} s{}", if self.playing { "" } else { " paused" });
        }
        if (f.w, f.h) != self.size {
            s += &format!("  {:.0}%", 100.0 * f.w as f64 / self.size.0 as f64);
        }
        if f.sample > 0 && f.sample < self.rest_samples {
            s += &format!("  sum {}/{}", f.sample, self.rest_samples);
        }
        if f.unfinished > 0 {
            s += "  incomplete";
        }
        use crate::shapes::March;
        match f.march {
            Some(March::Sampling) => s += "  formulas measured",
            Some(_) => s += &format!("  {}", crate::shapes::proof_label(f.unsure[0])),
            None if f.unsure[0] > 0 => s += &format!("  {} unsure", f.unsure[0]),
            None => {}
        }
        if let Some((n, of)) = f.prep {
            s += &format!("  preparing proof {n} of {of}");
        }
        s
    }

    pub fn title(&self) -> String {
        match &self.last {
            Some(f) if !self.loading => {
                let stale = self.stale.as_ref().map_or(String::new(), |why| format!("  (the last save would not open: {})", why.lines().next().unwrap_or("")));
                let picked = self.picked.as_ref().map_or(String::new(), |p| format!("  picked {}", p.say()));
                format!("ink: {}{}  {}  {} on {}{picked}{stale}", self.name, self.said_guess(), self.say(f, f.ms()), f.look.name(), self.gpu.name())
            }
            _ if !self.loading && self.stale.is_some() => format!("ink: {}", self.said_unread().unwrap_or_default()),
            _ => format!("ink: loading {}  ({} shaders made)", self.name, crate::lit::SHADERS_MADE.load(std::sync::atomic::Ordering::Relaxed).wrapping_sub(self.shaders_before)),
        }
    }
}
