//! A moving picture's pass before the eye's: each pixel's guess at its body from the picture
//! before (reproj_seed.wgsl). The eye reads it (eye.wgsl, the `//P:` lines) and walks that body
//! first, tightening `best` before walking the solid tree.
//!
//! Only moving pictures take guesses (with a small camera step: `dot(fwd, prev_fwd) > 0.94`), so
//! a still picture does zero extra work and stays identical bit for bit.

use super::shots::{Cam, Lit};
use super::{PASS_NAMES, Set};
use wgpu::BufferUsages as U;

/// The eye's binding for the guesses texture (0 extra storage buffers).
pub(super) const EYE_BINDINGS: [u32; 1] = [32];
/// A pixel's bytes here: one `r32uint` instance guess.
pub const SEED_BYTES: u64 = 4;
const SEED_PASS: usize = 11;
/// Skip temporal guesses on large camera teleports / view-preset snaps (> ~20 deg).
const MIN_FWD_DOT: f32 = 0.94;

fn seeds_made() -> bool {
    std::env::var("WFH_SEEDS").map_or(true, |v| v != "0")
}

fn facing(c: &Cam) -> [f32; 3] {
    let (u, r) = (c.up, c.right);
    let mut f = [u[1] * r[2] - u[2] * r[1], u[2] * r[0] - u[0] * r[2], u[0] * r[1] - u[1] * r[0]];
    if f[0] * c.fwd[0] + f[1] * c.fwd[1] + f[2] * c.fwd[2] < 0.0 {
        f = [-f[0], -f[1], -f[2]];
    }
    let len = (f[0] * f[0] + f[1] * f[1] + f[2] * f[2]).sqrt().max(1e-9);
    [f[0] / len, f[1] / len, f[2] / len]
}

struct Tex {
    size: (u32, u32),
    view: wgpu::TextureView,
}

impl Tex {
    fn new(device: &wgpu::Device, (w, h): (u32, u32)) -> Tex {
        let t = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("the bodies to walk first"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R32Uint,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        Tex { size: (w, h), view: t.create_view(&Default::default()) }
    }
}

/// A picture the eye's pass drew: where from, and of which tree.
#[derive(Clone, Copy)]
struct Shown {
    eye: [f64; 3],
    cam: Cam,
    root: u32,
}

pub(super) struct Pre {
    device: wgpu::Device,
    /// Whether moving pictures take guesses at all (on unless WFH_SEEDS=0).
    seeds: bool,
    seed: wgpu::ComputePipeline,
    before: wgpu::Buffer,
    tex: Tex,
    group: Option<wgpu::BindGroup>,
    stale: bool,
    seeding: bool,
    /// The picture being drawn, and how many of its rows, from the top, the eye has.
    now: Option<Shown>,
    rows: u32,
    forgot: bool,
    pub(super) old_hits: Option<wgpu::Buffer>,
}

impl Pre {
    pub(super) fn new(device: &wgpu::Device, checked: bool) -> Pre {
        let seed = crate::frame::pipeline(device, "seed", include_str!("reproj_seed.wgsl"), checked, None, true);
        let before = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("the picture before's camera"),
            size: size_of::<Cam>() as u64,
            usage: U::UNIFORM | U::COPY_DST,
            mapped_at_creation: false,
        });
        Pre {
            device: device.clone(),
            seeds: seeds_made(),
            seed,
            before,
            tex: Tex::new(device, (1, 1)),
            group: None,
            stale: false,
            seeding: false,
            now: None,
            rows: 0,
            forgot: false,
            old_hits: None,
        }
    }

    /// The bytes held that are no pixel's (those are `SEED_BYTES` each).
    pub(super) fn bytes(&self) -> u64 {
        self.before.size()
    }

    pub(super) fn view(&self) -> &wgpu::TextureView {
        &self.tex.view
    }

    pub(super) fn shrink(&mut self, pixels: u64) {
        let (w, h) = self.tex.size;
        if u64::from(w) * u64::from(h) > pixels {
            self.tex = Tex::new(&self.device, (1, 1));
        }
    }

    pub(super) fn bind(&mut self, cam: &wgpu::Buffer, gbuf: &wgpu::Buffer) {
        self.group = Some(self.group_for(cam, gbuf));
    }

    fn group_for(&self, cam: &wgpu::Buffer, gbuf: &wgpu::Buffer) -> wgpu::BindGroup {
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.seed.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: cam.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: self.before.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: gbuf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&self.tex.view) },
            ],
        })
    }

    /// What the picture before saw is gone (its buffer made again): no guesses from it.
    pub(super) fn forget(&mut self) {
        self.forgot = true;
    }

    /// Other trees shown: nothing the picture before saw is a guess.
    pub(super) fn show(&mut self) {
        (self.now, self.stale, self.seeding) = (None, false, false);
    }

    /// A picture's camera and light set: returns the camera as the passes read it (`right.w` = 1
    /// for packed 16+16 eye+blocker guesses when `inst_count < 65535`, 2 for raw 32-bit eye
    /// guesses otherwise) and whether the texture grew (seed readers' bind groups need rebinding).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn set(&mut self, queue: &wgpu::Queue, eye: [f64; 3], cam: &Cam, light: &Lit, moving: bool, inst_count: usize, room: u64) -> (Cam, bool) {
        let kept = !std::mem::take(&mut self.forgot);
        let before = self.now.take().filter(|n| kept && self.rows >= n.cam.height);
        (self.stale, self.seeding, self.rows) = (false, false, 0);
        let mut out = *cam;
        out.right[3] = 0.0;
        let most = self.device.limits().max_texture_dimension_2d;
        if !self.seeds || cam.width == 0 || cam.height == 0 || cam.width > most || cam.height > most {
            return (out, false);
        }
        let mut grown = false;
        if let Some(b) = before.filter(|b| {
            if !(moving && b.root == light.solid) {
                return false;
            }
            let (f0, bf0) = (facing(cam), facing(&b.cam));
            f0[0] * bf0[0] + f0[1] * bf0[1] + f0[2] * bf0[2] > MIN_FWD_DOT
        }) {
            grown = cam.width > self.tex.size.0 || cam.height > self.tex.size.1;
            if grown {
                // A tall window after a wide one must not allocate their bounding square.
                let grow = |old, need| super::grow(u64::from(old), u64::from(need)).min(u64::from(most)) as u32;
                let (w, h) = (grow(self.tex.size.0, cam.width), grow(self.tex.size.1, cam.height));
                let exact = (cam.width, cam.height);
                self.tex = if (w, h) != exact && u64::from(w) * u64::from(h) <= room {
                    crate::readback::gpu_errors(&self.device, || Ok(Tex::new(&self.device, (w, h)))).unwrap_or_else(|_| Tex::new(&self.device, exact))
                } else {
                    Tex::new(&self.device, exact)
                };
            }
            let from: [f32; 3] = std::array::from_fn(|k| (b.eye[k] - eye[k]) as f32);
            let far = (0..3).map(|k| (light.centre[k] as f64 - eye[k]).powi(2)).sum::<f64>().sqrt() as f32;
            queue.write_buffer(&self.before, 0, bytemuck::bytes_of(&Cam { eye: [from[0], from[1], from[2], far], ..b.cam }));
            self.seeding = true;
            out.right[3] = if inst_count < 65535 { 1.0 } else { 2.0 };
        }
        (self.stale, self.now) = (self.seeding, Some(Shown { eye, cam: *cam, root: light.solid }));
        (out, grown)
    }

    /// Before the eye's pass over `pixels`: generate moving-frame guesses once before `gbuf` is overwritten.
    pub(super) fn encode<'a>(
        &mut self,
        enc: &mut wgpu::CommandEncoder,
        cam: &wgpu::Buffer,
        pixels: Set,
        clock: &mut dyn FnMut(usize, bool, bool) -> Option<wgpu::ComputePassTimestampWrites<'a>>,
    ) {
        let old = self.old_hits.take();
        let Some(now) = self.now else { return };
        let (w, h) = (now.cam.width, now.cam.height);
        if let Set::Rows { from, rows } = pixels
            && from <= self.rows
        {
            self.rows = self.rows.max(from.saturating_add(rows).min(h));
        }
        if !std::mem::take(&mut self.stale) || !self.seeding {
            return;
        }
        let previous = old.map(|b| self.group_for(cam, &b));
        let group = previous.as_ref().or(self.group.as_ref()).expect("bound");
        let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some(PASS_NAMES[SEED_PASS]), timestamp_writes: clock(SEED_PASS, true, true) });
        pass.set_pipeline(&self.seed);
        pass.set_bind_group(0, group, &[]);
        pass.dispatch_workgroups(w.div_ceil(8), h.div_ceil(8), 1);
    }
}
