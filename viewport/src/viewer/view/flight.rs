//! Frames in flight: a picture's readback still on its way, a resting picture drawn band by
//! band, a snapshot taken between bands.

use super::pace::BESIDE_MS;
use super::{Frame, Owner, PendingFrame, Viewer};
use crate::lit::Counts;
use crate::viewer::draw::counts_fit;
use std::time::Instant;

impl Viewer {
    #[cfg(test)]
    pub(crate) fn snapshot_frame(&mut self, target: &wgpu::TextureView) -> Result<Option<Frame>, String> {
        self.snapshot_step(target, true).map(Option::flatten)
    }

    pub(crate) fn snapshot_step(&mut self, target: &wgpu::TextureView, wait: bool) -> Result<Option<Option<Frame>>, String> {
        if !wait {
            if self.in_flight() {
                self.poll_checked().inspect_err(|why| self.frame_failed(why))?;
            }
            if let Some(done) = self.snapshot_drawn.take() {
                return done.map(|f| Some(Some(f)));
            }
            if self.in_flight() {
                return Ok(None);
            }
        }
        if self.resting_frame.as_ref().is_some_and(|r| r.picture.drawn.share < 1.0) {
            self.cancel_resting();
        }
        let reshow = self.reshow;
        self.in_snapshot = true;
        let result = if wait {
            self.finish_pending(true).and_then(|_| self.render_frame(target, false, false)).map(Some)
        } else {
            self.snapshot_nowait = true;
            let frame = self.render_frame(target, true, false);
            self.snapshot_nowait = false;
            frame.map(|frame| (frame.is_some() || !(self.resting_in_progress() || self.snapshot_queued())).then_some(frame))
        };
        self.in_snapshot = false;
        let result = result.inspect_err(|why| self.frame_failed(why));
        let drew = matches!(result, Ok(Some(Some(_)))) || self.snapshot_queued();
        self.reshow = reshow || drew;
        result.map(|frame| frame.map(|frame| frame.or(self.last)))
    }

    fn snapshot_queued(&self) -> bool {
        self.pending_frame.as_ref().is_some_and(|p| p.owner == Owner::Snapshot)
    }

    pub(crate) fn drop_snapshot(&mut self) {
        self.snapshot_accumulating = false;
        if let Some(p) = self.pending_frame.as_mut().filter(|p| p.owner == Owner::Snapshot) {
            p.owner = Owner::Dropped;
        }
        self.snapshot_drawn = None;
    }

    pub(crate) fn frame_pending(&self) -> bool {
        self.in_flight() || self.completed_live.is_some()
    }

    fn in_flight(&self) -> bool {
        self.pending_frame.is_some() || self.cancelled_band.is_some() || self.resting_frame.as_ref().is_some_and(|r| r.pending.is_some())
    }

    pub(crate) fn resting_in_progress(&self) -> bool {
        self.resting_frame.is_some()
    }

    pub(crate) fn submit_frame(&mut self, target: &wgpu::TextureView) -> Result<Option<Frame>, String> {
        debug_assert!(!self.frame_pending());
        self.render_frame(target, true, true).inspect_err(|why| self.frame_failed(why))
    }

    pub(crate) fn poll_frame(&mut self) -> Result<Option<Frame>, String> {
        self.poll_checked().inspect_err(|why| self.frame_failed(why))?;
        self.completed_live.take().transpose()
    }

    fn poll_checked(&mut self) -> Result<(), String> {
        if let Some(r) = &mut self.resting_frame {
            self.gpu.check_alive().and_then(|_| r.finish_band(&self.gpu, &mut self.clock, self.model.as_ref().unwrap(), false))
        } else {
            self.finish_pending(false)
        }
    }

    pub(super) fn cancel_resting(&mut self) {
        if let Some(resting) = self.resting_frame.take() {
            self.cancelled_band = resting.pending.map(|band| band.read);
            self.clock.finish_read(&self.gpu, &[], 0.0);
            if !resting.picture.again {
                self.drawn = None;
            }
            self.show_was = None;
            self.samples = 0;
            self.dirty = true;
        }
    }

    pub(super) fn finish_resting_for_pick(&mut self) {
        let Some(mut resting) = self.resting_frame.take() else { return };
        let Some(model) = self.model.take() else {
            self.resting_frame = Some(resting);
            return;
        };
        let drawn = resting.picture.drawn;
        let gpu = self.gpu.clone();
        let res = crate::readback::gpu_errors(&gpu.device, || {
            loop {
                resting.finish_band(&gpu, &mut self.clock, &model, true)?;
                if resting.draw.done() {
                    let _ = resting.draw.finish(&model, &gpu)?;
                    return Ok(());
                }
                if resting.pending.is_none() {
                    resting.pending = Some(model.start_band(&gpu, &self.clock, drawn.look, &mut resting.draw)?);
                }
            }
        });
        self.model = Some(model);
        match res {
            Ok(()) => {
                self.drawn = Some(drawn);
                self.dirty = true;
            }
            Err(why) => self.frame_failed(&why),
        }
    }

    pub(super) fn frame_failed(&mut self, why: &str) {
        self.pending_frame = None;
        self.resting_frame = None;
        self.cancelled_band = None;
        self.clock.finish_read(&self.gpu, &[], 0.0);
        (self.drawn, self.show_was, self.kept) = (None, None, None);
        self.samples = 0;
        // The sizing trial may have failed after replacing the model's buffers.
        self.unbind_passes();
        self.gpu.check_loss_after_failure();
        self.dirty = self.gpu.loss().is_none();
        self.leapt = true;
        self.warnings.push(format!("drawing the frame failed: {why}"));
    }

    pub(super) fn finish_pending(&mut self, wait: bool) -> Result<(), String> {
        if let Some(read) = &self.cancelled_band {
            let ready = if wait { Some(read.wait(&self.gpu.device)) } else { read.poll(&self.gpu.device) };
            if let Some(ready) = ready {
                self.cancelled_band = None;
                ready?;
            }
            return Ok(());
        }
        let Some(pending) = &mut self.pending_frame else { return Ok(()) };
        let late = (self.playing || self.sliding) && pending.owner == Owner::Live && pending.start.elapsed().as_secs_f64() * 1e3 > (self.moving_ms - BESIDE_MS).max(1.0);
        let ready = if wait { Some(pending.read.wait(&self.gpu.device)) } else { pending.read.poll(&self.gpu.device) };
        let Some(ready) = ready else {
            // A late poll alone says nothing about completion. A still-pending read does.
            pending.missed |= late;
            return Ok(());
        };
        let pending = self.pending_frame.take().unwrap();
        let receipt = self.read_pending(&pending, ready);
        if let Err(why) = &receipt {
            self.frame_failed(why);
        }
        match pending.owner {
            Owner::Live => self.completed_live = Some(receipt),
            Owner::Snapshot => self.snapshot_drawn = Some(receipt),
            Owner::Dropped => {}
        }
        Ok(())
    }

    fn read_pending(&mut self, pending: &PendingFrame, ready: Result<(Vec<u8>, Instant), String>) -> Result<Frame, String> {
        let (bytes, at) = ready?;
        let (mut f, counts) = self.single_frame(pending, &bytes, at)?;
        if let Some(model) = self.model.as_ref().filter(|_| self.drawn.is_some()) {
            f.unfinished += u32::from(model.cut_short(counts));
            model.note_single_round(f.w, f.h, counts);
            model.note_band_time(f.w.saturating_mul(f.h), f.ms());
            self.remember_single(f, pending);
        }
        Ok(f)
    }

    pub(super) fn single_frame(&mut self, pending: &PendingFrame, bytes: &[u8], at: Instant) -> Result<(Frame, Counts), String> {
        let counts = Counts::of(bytes);
        let mut f = pending.frame;
        counts_fit(counts, f.w, f.h)?;
        f.wall_ms = (at - pending.start).as_secs_f64() * 1e3;
        f.gpu_ms = self.clock.finish_single(&self.gpu, bytes, f.wall_ms);
        f.submissions = 1;
        f.longest_ms = f.ms().max(self.clock.floor_ms);
        self.floor_ms += 0.2 * (self.clock.floor_ms - self.floor_ms);
        f.rounds = 1;
        f.unfinished = counts.left.saturating_add(counts.beyond);
        f.unsure = counts.unsure;
        f.deferred = counts.deferred;
        f.proving = counts.proving;
        f.add_passes(&self.clock.each);
        Ok((f, counts))
    }

    pub(super) fn remember_single(&mut self, f: Frame, pending: &PendingFrame) {
        if f.unfinished > 0 || f.unsure != [0, 0] {
            self.kept = None;
            self.moving_was = None;
            self.look_was = None;
            self.dirty = true;
        } else if !self.leapt && !self.sought && (f.gpu_ms.is_some() || !pending.deferred) {
            self.remember_timing(&f, pending.sized_by, pending.missed && pending.owner == Owner::Live);
        }
        if self.said_ms.is_none_or(|(_, at)| at.elapsed().as_secs_f64() > 0.25) {
            self.said_ms = Some((f.ms(), Instant::now()));
        }
        self.last = Some(f);
    }
}
