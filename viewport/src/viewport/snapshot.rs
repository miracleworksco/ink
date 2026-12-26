use super::{FrameInfo, Image, Viewport};
use crate::readback;
use std::time::Duration;

pub(super) struct Snapshot {
    tex: wgpu::Texture,
    view: wgpu::TextureView,
    bgra: bool,
    most: u32,
    drawn: u32,
    begun: bool,
    last: Option<FrameInfo>,
    read: Option<(readback::Pending, u32)>,
}

impl Snapshot {
    /// Some of it is drawn, or being drawn.
    pub(super) fn under_way(&self) -> bool {
        self.drawn > 0 || self.begun
    }
}

pub(super) const SNAPSHOT_POLL: Duration = Duration::from_millis(2);

impl Viewport {
    /// Blocks. At rest takes at most `most` pictures. The format must be 8-bit RGBA or BGRA.
    pub fn snapshot(&mut self, most: u32) -> Result<(Image, Option<FrameInfo>), String> {
        let mut shot = self.new_snapshot(most)?;
        loop {
            if let Some(done) = self.step_snapshot(&mut shot, true).transpose() {
                return done;
            }
        }
    }

    /// `snapshot` without waiting: finish it with `poll_snapshot`.
    pub fn start_snapshot(&mut self, most: u32) -> Result<(), String> {
        self.cancel_snapshot();
        self.snapshot = Some(Ok(self.new_snapshot(most)?));
        Ok(())
    }

    /// Never waits. Gives the result once, and none while what is shown is a guess or another build's (`ModelInfo::guessed`, `older`). Fails if the model, file or size changes before its pictures are drawn.
    pub fn poll_snapshot(&mut self) -> Option<Result<(Image, Option<FrameInfo>), String>> {
        let mut shot = match self.snapshot.take()? {
            Ok(shot) => shot,
            Err(why) => return Some(Err(why)),
        };
        let done = self.step_snapshot(&mut shot, false).transpose();
        match done {
            None => {
                // Host ticks and live frames also poll pipelines between async snapshot bands.
                // Once readback begins, the picture is fixed and swaps can resume.
                self.v.snapshot_accumulating = (shot.begun || shot.drawn > 0) && shot.read.is_none();
                self.snapshot = Some(Ok(shot));
            }
            Some(_) => self.v.drop_snapshot(),
        }
        done
    }

    pub fn snapshot_pending(&self) -> bool {
        self.snapshot.is_some()
    }

    pub fn cancel_snapshot(&mut self) {
        self.snapshot = None;
        self.v.drop_snapshot();
    }

    pub(super) fn stop_snapshot(&mut self, why: &str) {
        if let Some(Ok(shot)) = &self.snapshot
            && shot.read.is_none()
        {
            self.snapshot = Some(Err(format!("the snapshot was stopped: {why}")));
            self.v.drop_snapshot();
        }
    }

    fn new_snapshot(&mut self, most: u32) -> Result<Snapshot, String> {
        use wgpu::TextureFormat as F;
        let bgra = match self.format {
            F::Rgba8Unorm | F::Rgba8UnormSrgb => false,
            F::Bgra8Unorm | F::Bgra8UnormSrgb => true,
            f => return Err(format!("a snapshot reads back 8-bit RGBA or BGRA, not {f:?}")),
        };
        self.v.stop_sliding();
        let (w, h) = self.v.size;
        let gpu = self.v.gpu.clone();
        let (tex, view) = readback::gpu_errors(&gpu.device, || {
            gpu.check_alive()?;
            let tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("snapshot"),
                size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let view = tex.create_view(&Default::default());
            Ok((tex, view))
        })
        .inspect_err(|why| self.v.warnings.push(format!("creating the snapshot failed: {why}")))?;
        Ok(Snapshot { tex, view, bgra, most: most.max(1), drawn: 0, begun: false, last: None, read: None })
    }

    fn step_snapshot(&mut self, shot: &mut Snapshot, wait: bool) -> Result<Option<(Image, Option<FrameInfo>)>, String> {
        if let Some(why) = self.v.provisional {
            // A picture to keep is of the model itself.
            return if wait || !self.refining() { Err(format!("the model itself is not there yet: {why}")) } else { Ok(None) };
        }
        if shot.drawn == 0 && !shot.begun && self.strands.is_some() {
            // Its strands as they are at the moment it is of, which `tick` holds till they are there.
            self.follow_strands(self.v.time, if wait { None } else { Some(Duration::ZERO) });
            if self.strands_behind() {
                return Ok(None);
            }
            if let Some(why) = self.strands.as_ref().and_then(|s| s.failed().into_iter().next()) {
                return Err(why);
            }
        }
        // (Nor one with its ghosts' formulas a film, and one may be made while it is taken.)
        if shot.drawn < shot.most && !shot.begun && !self.v.exact(wait) {
            return Ok(None);
        }
        let gpu = self.v.gpu.clone();
        let size = (shot.tex.width(), shot.tex.height());
        let mut drew = false;
        while shot.read.is_none() {
            if shot.drawn == shot.most {
                let row = (4 * size.0).div_ceil(256) * 256;
                let read = readback::gpu_errors(&gpu.device, || {
                    let dst = readback::landing(&gpu.device, row as u64 * size.1 as u64);
                    let mut enc = gpu.device.create_command_encoder(&Default::default());
                    enc.copy_texture_to_buffer(
                        shot.tex.as_image_copy(),
                        wgpu::TexelCopyBufferInfo { buffer: &dst, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(size.1) } },
                        shot.tex.size(),
                    );
                    readback::submit(&gpu.device, &gpu.queue, enc, &dst, dst.size())
                });
                shot.read = Some((read.inspect_err(|why| self.v.warnings.push(format!("reading the snapshot failed: {why}")))?, row));
                break;
            }
            if !shot.begun {
                // Snapshot-only hosts need to pick up a prepared march before the first
                // sample. Keep the pipeline fixed for the rest of this picture.
                let was_snap = self.v.in_snapshot;
                self.v.in_snapshot |= shot.drawn > 0;
                self.tick(0.0);
                self.v.in_snapshot = was_snap;
                if shot.drawn > 0 && !self.v.wants_draw() && !self.v.moving() {
                    shot.most = shot.drawn;
                    continue;
                }
                shot.begun = true;
            }
            if drew && !wait {
                return Ok(None);
            }
            let Some(frame) = self.v.snapshot_step(&shot.view, wait)? else { return Ok(None) };
            shot.last = frame.as_ref().map(FrameInfo::of).or(shot.last);
            (shot.drawn, shot.begun, drew) = (shot.drawn + 1, false, true);
        }
        let (read, row) = shot.read.as_ref().unwrap();
        let ready = if wait { Some(read.wait(&gpu.device)) } else { read.poll(&gpu.device) };
        let Some(ready) = ready else { return Ok(None) };
        let (b, _) = ready.inspect_err(|why| self.v.warnings.push(format!("reading the snapshot failed: {why}")))?;
        let (w, h, row) = (size.0 as usize, size.1 as usize, *row as usize);
        let mut rgba = Vec::with_capacity(4 * w * h);
        for y in 0..h {
            for p in b[y * row..y * row + 4 * w].as_chunks::<4>().0 {
                rgba.extend_from_slice(&if shot.bgra { [p[2], p[1], p[0], p[3]] } else { *p });
            }
        }
        Ok(Some((Image { width: size.0, height: size.1, rgba }, shot.last)))
    }
}
