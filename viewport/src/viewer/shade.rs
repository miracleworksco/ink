use crate::lit::Passes;

pub const PLAIN: &str = include_str!("shade.wgsl");
pub const SHOW: &str = include_str!("show.wgsl");

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Keep {
    Nothing,
    Remember,
    Before([[f64; 3]; 4]),
}

pub type Axes = [[f64; 3]; 4];

pub struct Shade {
    pipelines: [wgpu::RenderPipeline; 2],
    window: wgpu::Buffer,
    groups: Option<[wgpu::BindGroup; 2]>,
    kept: Option<wgpu::Buffer>,
    empty: wgpu::Buffer,
    half: u32,
    selected: wgpu::Buffer,
    has_selection: bool,
    motion: wgpu::Buffer,
    has_motion: bool,
    wants_light: bool,
}

impl Shade {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Shade {
        let pipelines = [("plain", PLAIN), ("show", SHOW)].map(|(label, text)| fullscreen(device, label, text, format.into()));
        let window = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("window"),
            size: SHOW_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let empty = kept_buffer(device, 16);
        let selected = selection_buffer(device, 4);
        let motion = motion_buffer(device, MOTION_BYTES);
        Shade { pipelines, window, groups: None, kept: None, empty, half: 0, selected, has_selection: false, motion, has_motion: false, wants_light: format.is_srgb() }
    }

    pub fn history_bytes(&self) -> u64 {
        self.kept.as_ref().map_or(0, wgpu::Buffer::size)
    }

    pub fn can_keep(device: &wgpu::Device, pixels: u64) -> bool {
        let limits = device.limits();
        pixels.saturating_mul(HISTORY_BYTES_PER_PIXEL) <= limits.max_buffer_size.min(limits.max_storage_buffer_binding_size)
    }

    pub fn bind(&mut self, device: &wgpu::Device, [cam, seen, veil, image]: [&wgpu::Buffer; 4], history_pixels: u64, buffers_changed: bool) {
        let held = self.history_bytes() / HISTORY_BYTES_PER_PIXEL;
        let room = if history_pixels <= held / 4 { history_pixels } else { crate::lit::grow(held, history_pixels) };
        let history_changed = room != held;
        if !buffers_changed && !history_changed && self.groups.is_some() {
            return;
        }
        if history_changed {
            self.unbind();
            self.kept = (room != 0).then(|| {
                let make = |n| kept_buffer(device, n * HISTORY_BYTES_PER_PIXEL);
                if room > history_pixels && Self::can_keep(device, room) {
                    return crate::readback::gpu_errors(device, || Ok(make(room))).unwrap_or_else(|_| make(history_pixels));
                }
                make(history_pixels)
            });
        }
        fn e(binding: u32, b: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
            wgpu::BindGroupEntry { binding, resource: b.as_entire_binding() }
        }
        let plain = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.pipelines[0].get_bind_group_layout(0),
            entries: &[e(0, cam), e(1, seen), e(2, &self.window), e(3, veil), e(4, &self.selected)],
        });
        let lit = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.pipelines[1].get_bind_group_layout(0),
            entries: &[
                e(0, cam),
                e(1, image),
                e(2, &self.window),
                e(3, seen),
                e(4, self.kept.as_ref().unwrap_or(&self.empty)),
                e(5, &self.selected),
                e(6, veil),
                e(7, &self.motion),
            ],
        });
        self.groups = Some([plain, lit]);
    }

    pub(crate) fn set_selected(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, passes: Option<&Passes>, instances: &[u32]) {
        let words = instances.iter().max().map_or(1, |&i| i as usize / 32 + 1);
        let mut mask = vec![0u32; words.max(self.selected.size() as usize / 4)];
        for &i in instances {
            mask[i as usize / 32] |= 1 << (i % 32);
        }
        let bytes = bytemuck::cast_slice(&mask);
        if bytes.len() as u64 > self.selected.size() {
            self.selected = selection_buffer(device, bytes.len() as u64);
            if self.groups.is_some()
                && let Some(passes) = passes
            {
                self.bind(device, [&passes.cam, &passes.gbuf, &passes.veil, &passes.image], self.history_bytes() / HISTORY_BYTES_PER_PIXEL, true);
            }
        }
        queue.write_buffer(&self.selected, 0, bytes);
        self.has_selection = !instances.is_empty();
    }

    /// How each placed body moved since the window picture before
    /// (`rigid_motion`), for the next `draw` that keeps from before; `None`
    /// where nothing moved (the eye's move alone: nothing written).
    pub fn set_motion(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, motion: Option<&[[f32; 12]]>) {
        self.has_motion = motion.is_some_and(|m| !m.is_empty());
        let Some(motion) = motion.filter(|_| self.has_motion) else { return };
        let bytes: &[u8] = bytemuck::cast_slice(motion);
        if bytes.len() as u64 > self.motion.size() {
            self.motion = motion_buffer(device, (bytes.len() as u64).next_power_of_two());
            self.groups = None;
        }
        queue.write_buffer(&self.motion, 0, bytes);
    }

    pub fn unbind(&mut self) {
        self.groups = None;
        self.kept = None;
        self.half = 0;
    }

    pub fn discard_last(&mut self) {
        self.half = 1 - self.half;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass,
        (w, h): (u32, u32),
        lit: bool,
        now: Axes,
        scale: f64,
        jitter: (f64, f64),
        floor: Option<f32>,
        keep: Keep,
    ) {
        if self.groups.is_none() {
            return;
        }
        let (mode, before) = match keep {
            Keep::Nothing => (0.0, now),
            Keep::Before(b) => (1.0, b),
            Keep::Remember => (2.0, now),
        };
        let aspect = w as f64 / h as f64;
        let has_selection = u32::from(self.has_selection);
        let mut u: Vec<f32> = vec![w as f32, h as f32, self.wants_light as u32 as f32, if lit { mode } else { has_selection as f32 }];
        u.extend([jitter.0 as f32, jitter.1 as f32, floor.unwrap_or(0.0), floor.is_some() as u32 as f32]);
        for axes in [now, before] {
            for (k, v) in axes.iter().enumerate() {
                let w = match k {
                    1 => aspect,
                    3 => scale,
                    _ => 0.0,
                };
                u.extend([v[0] as f32, v[1] as f32, v[2] as f32, w as f32]);
            }
        }
        let has_motion = u32::from(lit && self.has_motion && matches!(keep, Keep::Before(_)));
        u.extend([f32::from_bits(self.half), f32::from_bits(has_selection), f32::from_bits(has_motion), 0.0]);
        queue.write_buffer(&self.window, 0, bytemuck::cast_slice(&u));
        if lit && keep != Keep::Nothing {
            self.half = 1 - self.half;
        }
        let groups = self.groups.as_ref().unwrap();
        pass.set_pipeline(&self.pipelines[lit as usize]);
        pass.set_bind_group(0, &groups[lit as usize], &[]);
        pass.draw(0..3, 0..1);
    }
}

pub(crate) fn fullscreen(device: &wgpu::Device, label: &str, text: &str, target: wgpu::ColorTargetState) -> wgpu::RenderPipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(label), source: wgpu::ShaderSource::Wgsl(text.into()) });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: None,
        vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some("fs"), compilation_options: Default::default(), targets: &[Some(target)] }),
        multiview_mask: None,
        cache: None,
    })
}

/// A render pass drawing over `target`.
pub(crate) fn over<'e>(
    enc: &'e mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    label: &'static str,
    load: wgpu::LoadOp<wgpu::Color>,
    timestamp_writes: Option<wgpu::RenderPassTimestampWrites>,
) -> wgpu::RenderPass<'e> {
    enc.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations { load, store: wgpu::StoreOp::Store },
        })],
        depth_stencil_attachment: None,
        timestamp_writes,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

const SHOW_BYTES: u64 = 11 * 16;
const MOTION_BYTES: u64 = 48;
/// `rigid_motion`'s word for a body that does not move rigidly: no point on
/// it is where a rigid motion from before would put it (show.wgsl reads
/// any `|w| > 1e30` so).
pub const NOT_RIGID: f32 = 1e38;

/// For each placed body, the move from where its points are now (relative
/// to the eye now) to where they were in the window picture before
/// (relative to the eye then): rows of `[M | t]`, `M = R_before R_now⁻¹`,
/// `t = M eye_now + (t_before - M t_now) - eye_before`, worked in f64 so far
/// eyes lose nothing. A body that does not move keeps `M = I` and
/// `t = eye_now - eye_before`, show.wgsl's move without motion. A body whose
/// shape changes with time (`deforming`), or whose placement cannot be
/// undone, is `NOT_RIGID`: its pixels start afresh.
pub fn rigid_motion(before: &[[f32; 12]], now: &[[f32; 12]], deforming: &[bool], eye_before: [f64; 3], eye_now: [f64; 3]) -> Vec<[f32; 12]> {
    let not_rigid = [0.0, 0.0, 0.0, NOT_RIGID, 0.0, 0.0, 0.0, NOT_RIGID, 0.0, 0.0, 0.0, NOT_RIGID];
    before
        .iter()
        .zip(now)
        .enumerate()
        .map(|(i, (b, n))| {
            if deforming.get(i).copied().unwrap_or(false) {
                return not_rigid;
            }
            if b == n {
                let t: [f64; 3] = std::array::from_fn(|k| eye_now[k] - eye_before[k]);
                return [1.0, 0.0, 0.0, t[0] as f32, 0.0, 1.0, 0.0, t[1] as f32, 0.0, 0.0, 1.0, t[2] as f32];
            }
            let (b, n) = (b.map(f64::from), n.map(f64::from));
            let r = |x: &[f64; 12], i: usize, j: usize| x[i * 4 + j];
            let det = r(&n, 0, 0) * (r(&n, 1, 1) * r(&n, 2, 2) - r(&n, 1, 2) * r(&n, 2, 1)) - r(&n, 0, 1) * (r(&n, 1, 0) * r(&n, 2, 2) - r(&n, 1, 2) * r(&n, 2, 0))
                + r(&n, 0, 2) * (r(&n, 1, 0) * r(&n, 2, 1) - r(&n, 1, 1) * r(&n, 2, 0));
            if !det.is_finite() || det.abs() < 1e-18 {
                return not_rigid;
            }
            // The inverse of `now`'s rotation: the cofactors' transpose over the determinant.
            let inv: [[f64; 3]; 3] = std::array::from_fn(|i| {
                std::array::from_fn(|j| {
                    let (a, c) = ((j + 1) % 3, (j + 2) % 3);
                    let (p, q) = ((i + 1) % 3, (i + 2) % 3);
                    (r(&n, a, p) * r(&n, c, q) - r(&n, a, q) * r(&n, c, p)) / det
                })
            });
            let m: [[f64; 3]; 3] = std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| r(&b, i, k) * inv[k][j]).sum()));
            let mut out = [0f32; 12];
            for i in 0..3 {
                // (M eye_now + t_before - M t_now - eye_before): M (eye_now - t_now) + (t_before - eye_before).
                let t: f64 = (0..3).map(|k| m[i][k] * (eye_now[k] - n[k * 4 + 3])).sum::<f64>() + (b[i * 4 + 3] - eye_before[i]);
                out[i * 4..i * 4 + 4].copy_from_slice(&[m[i][0] as f32, m[i][1] as f32, m[i][2] as f32, t as f32]);
            }
            if out.iter().all(|v| v.is_finite()) { out } else { not_rigid }
        })
        .collect()
}
const HISTORY_BYTES_PER_PIXEL: u64 = 32;

fn kept_buffer(device: &wgpu::Device, bytes: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor { label: Some("window pictures kept"), size: bytes, usage: wgpu::BufferUsages::STORAGE, mapped_at_creation: false })
}

fn motion_buffer(device: &wgpu::Device, bytes: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("rigid motion"),
        size: bytes,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn selection_buffer(device: &wgpu::Device, bytes: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("selected instances"),
        size: bytes,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

#[cfg(test)]
mod tests {
    use super::{NOT_RIGID, rigid_motion};

    fn place(xf: &[f32; 12], p: [f64; 3]) -> [f64; 3] {
        std::array::from_fn(|i| (0..3).map(|k| xf[i * 4 + k] as f64 * p[k]).sum::<f64>() + xf[i * 4 + 3] as f64)
    }
    fn carry(m: &[f32; 12], p: [f64; 3]) -> [f64; 3] {
        let p = p.map(|v| v as f32);
        std::array::from_fn(|i| (m[i * 4] * p[0] + m[i * 4 + 1] * p[1] + m[i * 4 + 2] * p[2] + m[i * 4 + 3]) as f64)
    }
    fn turn_z(deg: f64, t: [f64; 3]) -> [f32; 12] {
        let (s, c) = deg.to_radians().sin_cos();
        [c, -s, 0.0, t[0], s, c, 0.0, t[1], 0.0, 0.0, 1.0, t[2]].map(|v| v as f32)
    }

    #[test]
    fn a_body_that_stays_moves_only_by_the_eye() {
        let xf = turn_z(30.0, [100_000.0, -2.0, 7.0]);
        let (before, now) = ([100_010.5, 3.0, 1.0], [99_990.25, 4.0, -2.0]);
        let m = rigid_motion(&[xf], &[xf], &[false], before, now)[0];
        let r = [m[0], m[1], m[2], m[4], m[5], m[6], m[8], m[9], m[10]];
        assert_eq!(r, [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]);
        assert_eq!([m[3], m[7], m[11]], [-20.25, 1.0, -3.0]);
    }

    #[test]
    fn a_point_on_a_moved_body_comes_back_to_where_it_was() {
        // 100 m out: f32 eyes or places would lose millimetres; the move is worked in f64.
        let far = [100_000.0, 100_000.0, 5_000.0];
        let at = |d: [f64; 3]| std::array::from_fn::<f64, 3, _>(|k| far[k] + d[k]);
        let cases = [
            (turn_z(0.0, at([0.0, 0.0, 0.0])), turn_z(0.0, at([12.5, -3.0, 0.75])), at([-400.0, 0.0, 50.0]), at([-400.0, 0.0, 50.0])),
            (turn_z(0.0, at([0.0, 0.0, 0.0])), turn_z(90.0, at([0.0, 0.0, 0.0])), at([-400.0, 0.0, 50.0]), at([-400.0, 0.0, 50.0])),
            (turn_z(10.0, at([1.0, 2.0, 3.0])), turn_z(55.0, at([-4.0, 9.0, 3.5])), at([-400.0, 20.0, 50.0]), at([-380.0, -95.0, 60.0])),
        ];
        for (before, now, eye_before, eye_now) in cases {
            let m = rigid_motion(&[before], &[now], &[false], eye_before, eye_now)[0];
            for body in [[0.0, 0.0, 0.0], [10.0, -4.0, 2.5], [-30.0, 25.0, -8.0]] {
                let (was, is) = (place(&before, body), place(&now, body));
                let back = carry(&m, std::array::from_fn(|k| is[k] - eye_now[k]));
                for k in 0..3 {
                    assert!((back[k] - (was[k] - eye_before[k])).abs() < 1e-4 * (was[k] - eye_before[k]).abs().max(1.0), "{back:?} vs {was:?} - {eye_before:?}");
                }
            }
        }
    }

    #[test]
    fn a_body_that_changes_shape_or_cannot_be_undone_starts_afresh() {
        let xf = turn_z(0.0, [1.0, 2.0, 3.0]);
        let flat = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        let m = rigid_motion(&[xf, xf, xf], &[xf, turn_z(5.0, [0.0; 3]), flat], &[false, true, false], [0.0; 3], [1.0; 3]);
        assert!(m[0][3].abs() < 1e30);
        assert!(m[1][3].abs() > 1e30 && m[2][3].abs() > 1e30 && m[1][3] == NOT_RIGID);
    }
}
