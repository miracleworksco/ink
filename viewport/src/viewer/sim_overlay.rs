//! Native GPU renderer for the unified `SimOverlay` contract.
//!
//! Zero cost when inactive: no pipelines or passes execute unless an overlay is visible.

use crate::overlay::{Colormap, ScalarFieldOverlay, SimOverlay, WitnessSeverity, colormap_srgb, normalize_scalar};
use crate::path_matches;
use crate::viewer::arrows::{Arrow, buffer_entry};
use crate::viewer::colorbar::Colorbar;
use crate::viewer::shade::Axes;

mod poly;
use poly::{Polylines, Segment};

pub const SIM_OVERLAY_WGSL: &str = include_str!("sim_overlay.wgsl");
pub const POLYLINES_WGSL: &str = include_str!("polylines.wgsl");
const NO_MASK: u32 = 0xffffffff;

#[repr(C)]
#[derive(bytemuck::Pod, bytemuck::Zeroable, Clone, Copy, Debug)]
pub struct OverlayUniform {
    pub win: [f32; 4],
    pub seen: [f32; 4],
    pub origin: [f32; 4],
    pub step: [f32; 4],
    pub dims: [u32; 4],
    pub info: [u32; 4],
}

#[repr(C)]
#[derive(bytemuck::Pod, bytemuck::Zeroable, Clone, Copy, Debug)]
pub struct WitnessGpu {
    pub a: [f32; 4],
    pub b: [f32; 4],
    pub color: [f32; 4],
    pub info: [u32; 4],
}

/// The parts (of `paths`) any of `prefixes` names, a bit each in `words` words.
fn part_mask(paths: &[String], prefixes: &[String], words: usize) -> Vec<u32> {
    let mut mask = vec![0u32; words];
    for (i, path) in paths.iter().enumerate() {
        if prefixes.iter().any(|q| path_matches(path, q)) {
            mask[i / 32] |= 1u32 << (i % 32);
        }
    }
    mask
}

pub struct SimOverlayPass {
    // Surface scalar + post-polyline witness passes (separate uniform buffers so both can encode in one submit)
    surf_pipeline: wgpu::RenderPipeline,
    surf_layout: wgpu::BindGroupLayout,
    surf_uniform: wgpu::Buffer,
    wit_uniform: wgpu::Buffer,
    surf_group: Option<wgpu::BindGroup>,
    wit_group: Option<wgpu::BindGroup>,
    volume_buf: wgpu::Buffer,
    part_vals_buf: wgpu::Buffer,
    masks_buf: wgpu::Buffer,
    witnesses_buf: wgpu::Buffer,

    // 4x MSAA 3D polylines + witness calipers pass
    poly: Polylines,

    // Colorbar HUD (drawn only when a scalar field is visible)
    colorbar: Colorbar,

    // Active state
    overlays: Vec<SimOverlay>,
    focused_witness: Option<(String, String)>,
    part_paths: Vec<String>,
    active_scalar: Option<(String, ScalarFieldOverlay)>,
    scalar_flags: u32,
    scalar_origin: [f32; 3],
    scalar_step: [f32; 3],
    scalar_dims: [u32; 3],
    mask_words: u32,
    part_vals_len: u32,
    witness_count: u32,
    vectors: Vec<Arrow>,
    /// `animates(overlays)`, kept as they are set (asked before each frame).
    animated: bool,
    wants_light: bool,
    dirty_gpu: bool,
}

/// A path's segment from `a` to `b` as it is drawn: its length, none where too short or not finite.
fn drawn(a: [f32; 3], b: [f32; 3]) -> Option<f32> {
    let d = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2) + (b[2] - a[2]).powi(2)).sqrt();
    (d > 1e-6 && d.is_finite()).then_some(d)
}

/// Whether any visible overlay draws a segment of a path that pulses (`PolylineOverlay::animated`).
fn animates(overlays: &[SimOverlay]) -> bool {
    overlays.iter().filter(|o| o.visible).flat_map(|o| &o.polylines).any(|p| p.animated && p.points_mm.windows(2).any(|w| drawn(w[0], w[1]).is_some()))
}

fn storage(device: &wgpu::Device, queue: &wgpu::Queue, label: &str, bytes: &[u8]) -> wgpu::Buffer {
    crate::readback::upload(device, queue, label, bytes, wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST)
}

impl SimOverlayPass {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let (uniform, ro_storage) = (wgpu::BufferBindingType::Uniform, wgpu::BufferBindingType::Storage { read_only: true });
        let entry = |binding, ty| buffer_entry(binding, wgpu::ShaderStages::FRAGMENT, ty);
        let surf_mod = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("sim-overlay"), source: wgpu::ShaderSource::Wgsl(SIM_OVERLAY_WGSL.into()) });
        let surf_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sim-overlay"),
            entries: &[
                entry(0, uniform),
                entry(1, uniform),
                entry(2, uniform),
                entry(3, ro_storage),
                entry(4, ro_storage),
                entry(5, ro_storage),
                entry(6, ro_storage),
                entry(7, ro_storage),
                entry(8, ro_storage),
            ],
        });
        let surf_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("sim-overlay"), bind_group_layouts: &[Some(&surf_layout)], immediate_size: 0 });
        let surf_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sim-overlay"),
            layout: Some(&surf_pl),
            vertex: wgpu::VertexState { module: &surf_mod, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &surf_mod,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format, blend: Some(wgpu::BlendState::ALPHA_BLENDING), write_mask: wgpu::ColorWrites::ALL })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let uniform_buf = |label| {
            let usage = wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST;
            device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: size_of::<OverlayUniform>() as u64, usage, mapped_at_creation: false })
        };
        let dummy_u32 = |label| storage(device, queue, label, bytemuck::cast_slice(&[0u32; 4]));
        Self {
            surf_pipeline,
            surf_layout,
            surf_uniform: uniform_buf("sim-overlay-uniform"),
            wit_uniform: uniform_buf("sim-witness-uniform"),
            surf_group: None,
            wit_group: None,
            volume_buf: dummy_u32("sim-volume"),
            part_vals_buf: dummy_u32("sim-part-vals"),
            masks_buf: dummy_u32("sim-masks"),
            witnesses_buf: storage(device, queue, "witnesses", bytemuck::bytes_of(&<WitnessGpu as bytemuck::Zeroable>::zeroed())),
            poly: Polylines::new(device, queue, format),
            colorbar: Colorbar::new(device, format),
            overlays: Vec::new(),
            focused_witness: None,
            part_paths: Vec::new(),
            active_scalar: None,
            scalar_flags: 0,
            scalar_origin: [0.0; 3],
            scalar_step: [1.0; 3],
            scalar_dims: [0; 3],
            mask_words: 1,
            part_vals_len: 0,
            witness_count: 0,
            vectors: Vec::new(),
            animated: false,
            wants_light: format.is_srgb(),
            dirty_gpu: false,
        }
    }

    pub fn overlays(&self) -> &[SimOverlay] {
        &self.overlays
    }

    pub fn vectors(&self) -> &[Arrow] {
        &self.vectors
    }

    pub fn has_scalar_pass(&self) -> bool {
        (self.scalar_flags & 1) != 0
    }

    pub fn has_witnesses(&self) -> bool {
        self.witness_count > 0
    }

    pub fn has_surface_pass(&self) -> bool {
        self.has_scalar_pass() || self.has_witnesses()
    }

    pub fn has_polylines(&self) -> bool {
        !self.poly.segments.is_empty()
    }

    pub fn has_colorbar(&self) -> bool {
        self.active_scalar.is_some()
    }

    pub fn is_active(&self) -> bool {
        self.has_surface_pass() || self.has_polylines() || !self.vectors.is_empty()
    }

    /// Whether a visible overlay pulses along a path it draws: the picture then changes with time
    /// alone, so the viewer shows it again each frame while it does (and never once none does).
    pub fn wants_animation(&self) -> bool {
        self.animated
    }

    pub fn bytes(&self) -> u64 {
        self.volume_buf.size() + self.part_vals_buf.size() + self.masks_buf.size() + self.witnesses_buf.size() + self.poly.bytes() + self.colorbar.bytes()
    }

    pub fn set_part_paths(&mut self, paths: Vec<String>) {
        if self.part_paths != paths {
            self.part_paths = paths;
            if !self.overlays.is_empty() {
                self.dirty_gpu = true;
            }
        }
    }

    pub fn set_overlays(&mut self, overlays: Vec<SimOverlay>) -> bool {
        if self.overlays == overlays {
            return false;
        }
        self.overlays = overlays;
        self.animated = animates(&self.overlays);
        self.dirty_gpu = true;
        if self.overlays.is_empty() {
            self.focused_witness = None;
            self.active_scalar = None;
            self.scalar_flags = 0;
            self.witness_count = 0;
            self.vectors.clear();
            self.poly.clear();
            self.colorbar.clear();
        }
        true
    }

    pub fn set_focused_witness(&mut self, focused: Option<(String, String)>) -> bool {
        if self.focused_witness == focused {
            return false;
        }
        self.focused_witness = focused;
        self.dirty_gpu = true;
        true
    }

    pub fn unbind(&mut self) {
        self.surf_group = None;
        self.wit_group = None;
        self.poly.unbind();
    }

    #[allow(clippy::too_many_arguments)]
    pub fn sync_and_bind(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        cam: &wgpu::Buffer,
        lit: &wgpu::Buffer,
        seen: &wgpu::Buffer,
        veil: &wgpu::Buffer,
        buffers_changed: bool,
    ) {
        let mut rebuilt = false;
        if self.dirty_gpu {
            self.rebuild_gpu(device, queue);
            self.dirty_gpu = false;
            rebuilt = true;
        }
        if !self.is_active() {
            self.unbind();
            return;
        }
        if buffers_changed || rebuilt || self.surf_group.is_none() || self.wit_group.is_none() {
            let make_surf_bg = |label, uniform: &wgpu::Buffer| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some(label),
                    layout: &self.surf_layout,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() },
                        wgpu::BindGroupEntry { binding: 1, resource: cam.as_entire_binding() },
                        wgpu::BindGroupEntry { binding: 2, resource: lit.as_entire_binding() },
                        wgpu::BindGroupEntry { binding: 3, resource: seen.as_entire_binding() },
                        wgpu::BindGroupEntry { binding: 4, resource: self.volume_buf.as_entire_binding() },
                        wgpu::BindGroupEntry { binding: 5, resource: self.part_vals_buf.as_entire_binding() },
                        wgpu::BindGroupEntry { binding: 6, resource: self.masks_buf.as_entire_binding() },
                        wgpu::BindGroupEntry { binding: 7, resource: self.witnesses_buf.as_entire_binding() },
                        wgpu::BindGroupEntry { binding: 8, resource: veil.as_entire_binding() },
                    ],
                })
            };
            self.surf_group = Some(make_surf_bg("sim-overlay", &self.surf_uniform));
            self.wit_group = Some(make_surf_bg("sim-witness", &self.wit_uniform));
        }
        self.poly.bind(device, cam, seen, lit, veil, buffers_changed || rebuilt);
    }

    fn rebuild_gpu(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        self.scalar_flags = 0;
        self.scalar_origin = [0.0; 3];
        self.scalar_step = [1.0; 3];
        self.scalar_dims = [0; 3];
        self.poly.segments.clear();
        self.poly.rewrite();
        self.vectors.clear();

        let n_parts = self.part_paths.len();
        let mask_words = n_parts.div_ceil(32).max(1);
        self.mask_words = mask_words as u32;

        // Deterministic rule: last visible overlay with scalar drives surface + colorbar.
        self.active_scalar = self.overlays.iter().filter(|o| o.visible).filter_map(|ov| Some((ov.title.clone(), ov.scalar.clone()?))).next_back();

        let mut masks: Vec<u32> = vec![0u32; mask_words]; // slot 0..mask_words reserved for scalar filter
        let mut vol_words: Vec<u32> = vec![f32::NAN.to_bits(); 4];
        let mut part_val_words: Vec<u32> = vec![f32::NAN.to_bits(); n_parts.max(1)];
        self.part_vals_len = n_parts as u32;

        if let Some((_, s)) = &self.active_scalar {
            let mut flags = 1u32; // FLAG_SCALAR
            if let Some(v) = &s.volume
                && v.is_valid()
                && !v.values.is_empty()
            {
                flags |= 2u32; // FLAG_VOLUME
                self.scalar_origin = v.origin_mm;
                self.scalar_step = v.step_mm;
                self.scalar_dims = v.dims;
                vol_words = v.values.iter().map(|x| x.to_bits()).collect();
            }
            if !s.part_values.is_empty() && n_parts > 0 {
                flags |= 4u32; // FLAG_PART_VALS
                for (i, path) in self.part_paths.iter().enumerate() {
                    if let Some(&val) = s.part_values.get(path).or_else(|| s.part_values.iter().find(|(k, _)| path_matches(path, k)).map(|(_, v)| v)) {
                        part_val_words[i] = val.to_bits();
                    }
                }
            }
            if !s.part_filter.is_empty() && n_parts > 0 {
                flags |= 8u32; // FLAG_SCALAR_FILTER
                masks = part_mask(&self.part_paths, &s.part_filter, mask_words);
            }
            if s.fluid {
                flags |= 16u32; // FLAG_FLUID
            }
            self.scalar_flags = flags;
        }

        let mut wit_gpu: Vec<WitnessGpu> = Vec::new();
        let mut poly_idx = 0usize;
        let segments = &mut self.poly.segments;
        for ov in self.overlays.iter().filter(|o| o.visible) {
            let ov_is_fluid = ov.scalar.as_ref().is_some_and(|s| s.fluid);
            for v in &ov.vectors {
                self.vectors.push(Arrow { origin: v.origin_mm.map(f64::from), vector: v.vector_mm.map(f64::from), color: v.color });
            }
            for p in &ov.polylines {
                if p.points_mm.len() < 2 {
                    continue;
                }
                let use_vals = p.values.len() == p.points_mm.len();
                let center = if p.colormap == Colormap::Coolwarm && p.min < 0.0 && p.max > 0.0 { 0.0 } else { 0.5 * (p.min + p.max) };
                let color = |i: usize| if use_vals { colormap_srgb(p.colormap, normalize_scalar(p.values[i], p.min, p.max, p.colormap, center)) } else { p.color };
                let flags = u32::from(p.directed) | (u32::from(p.animated) << 1);
                let radius = p.radius_mm.max(0.05);
                // Golden-ratio per-streamline phase stagger prevents transverse barcode banding across parallel tubes.
                let pitch = (radius * 34.0).max(4.2);
                let mut arc = ((poly_idx as f32 * 0.618_034).fract()) * pitch;
                poly_idx += 1;
                for (idx, pair) in p.points_mm.windows(2).enumerate() {
                    let (a, b) = (pair[0], pair[1]);
                    let Some(d) = drawn(a, b) else { continue };
                    segments.push(Segment { a, b, c0: color(idx), c1: color(idx + 1), radius, s0: arc, s1: arc + d, flags });
                    arc += d;
                }
            }
            for w in &ov.witnesses {
                let (a, b, is_seg) = w.geometry.endpoints();
                let focused = self.focused_witness.as_ref().is_some_and(|(oid, wid)| oid == &ov.id && wid == &w.id);
                let mask_offset = if w.parts.is_empty() || n_parts == 0 {
                    NO_MASK
                } else {
                    let off = masks.len() as u32;
                    masks.extend(part_mask(&self.part_paths, &w.parts, mask_words));
                    off
                };
                // On fluid overlays, render Info peak-probe reticles in high-contrast studio white so they
                // never collide with Viridis teal or Coolwarm blue.
                let color = if ov_is_fluid && w.severity == WitnessSeverity::Info { [0.96, 0.97, 0.99] } else { w.severity.srgb() };
                let tint_a = if focused { 0.44 } else { 0.28 };
                wit_gpu.push(WitnessGpu {
                    a: [a[0], a[1], a[2], w.radius_mm.max(0.25)],
                    b: [b[0], b[1], b[2], if is_seg { 1.0 } else { 0.0 }],
                    color: [color[0], color[1], color[2], tint_a],
                    info: [w.severity.id(), mask_offset, u32::from(focused), 0],
                });

                // Add a crisp 3D caliper connector for segment witnesses (visible via X-ray inside housings).
                if is_seg {
                    let (dx, dy, dz) = (b[0] - a[0], b[1] - a[1], b[2] - a[2]);
                    let d = (dx * dx + dy * dy + dz * dz).sqrt();
                    if d > 1e-4 && d.is_finite() {
                        let radius = (d * 0.14).clamp(0.08, 0.30).min((w.radius_mm * 0.12).max(0.08));
                        segments.push(Segment { a, b, c0: color, c1: color, radius, s0: 0.0, s1: d, flags: 0 });
                    }
                }
            }
        }

        self.witness_count = wit_gpu.len() as u32;
        if wit_gpu.is_empty() {
            wit_gpu.push(bytemuck::Zeroable::zeroed());
        }
        self.volume_buf = storage(device, queue, "sim-volume", bytemuck::cast_slice(&vol_words));
        self.part_vals_buf = storage(device, queue, "sim-part-vals", bytemuck::cast_slice(&part_val_words));
        self.masks_buf = storage(device, queue, "sim-masks", bytemuck::cast_slice(&masks));
        self.witnesses_buf = storage(device, queue, "sim-witnesses", bytemuck::cast_slice(&wit_gpu));
    }

    fn draw_with(&self, queue: &wgpu::Queue, pass: &mut wgpu::RenderPass, uniform: &wgpu::Buffer, group: &wgpu::BindGroup, u: OverlayUniform) {
        queue.write_buffer(uniform, 0, bytemuck::bytes_of(&u));
        pass.set_pipeline(&self.surf_pipeline);
        pass.set_bind_group(0, group, &[]);
        pass.draw(0..3, 0..1);
    }

    fn win(&self, (w, h): (u32, u32), dark_studio: bool) -> [f32; 4] {
        [w as f32, h as f32, u32::from(self.wants_light) as f32, u32::from(dark_studio) as f32]
    }

    pub fn draw_surface(&mut self, queue: &wgpu::Queue, pass: &mut wgpu::RenderPass, (w, h): (u32, u32), seen_jitter: (f64, f64), dark_studio: bool, include_witnesses: bool) {
        let do_scalar = self.has_scalar_pass();
        let do_wit = include_witnesses && self.has_witnesses();
        let Some(group) = self.surf_group.as_ref().filter(|_| (do_scalar || do_wit) && w != 0 && h != 0) else { return };
        let (min_v, max_v, center_v, cmap_id, opacity) = match &self.active_scalar {
            Some((_, s)) => (s.min, s.max, s.effective_center(), s.colormap.id(), s.opacity.clamp(0.0, 1.0)),
            None => (0.0, 1.0, 0.5, 0, 1.0),
        };
        let u = OverlayUniform {
            win: self.win((w, h), dark_studio),
            seen: [seen_jitter.0 as f32, seen_jitter.1 as f32, opacity, center_v],
            origin: [self.scalar_origin[0], self.scalar_origin[1], self.scalar_origin[2], min_v],
            step: [self.scalar_step[0], self.scalar_step[1], self.scalar_step[2], max_v],
            dims: [self.scalar_dims[0], self.scalar_dims[1], self.scalar_dims[2], if do_scalar { self.scalar_flags } else { 0 }],
            info: [cmap_id, if do_wit { self.witness_count } else { 0 }, self.mask_words, self.part_vals_len],
        };
        self.draw_with(queue, pass, &self.surf_uniform, group, u);
    }

    pub fn draw_witnesses(&mut self, queue: &wgpu::Queue, pass: &mut wgpu::RenderPass, (w, h): (u32, u32), seen_jitter: (f64, f64), dark_studio: bool) {
        let Some(group) = self.wit_group.as_ref().filter(|_| self.has_witnesses() && w != 0 && h != 0) else { return };
        let u = OverlayUniform {
            win: self.win((w, h), dark_studio),
            seen: [seen_jitter.0 as f32, seen_jitter.1 as f32, 1.0, 0.5],
            origin: [0.0; 4],
            step: [1.0; 4],
            dims: [0; 4],
            info: [0, self.witness_count, self.mask_words, self.part_vals_len],
        };
        self.draw_with(queue, pass, &self.wit_uniform, group, u);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_polylines(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        enc: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        size: (u32, u32),
        now: Axes,
        scale: f64,
        seen_jitter: (f64, f64),
        time_s: f64,
    ) {
        self.poly.draw(device, queue, enc, target, size, now, scale, seen_jitter, time_s);
    }

    pub fn draw_colorbar(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, pass: &mut wgpu::RenderPass, size: (u32, u32), dpi: f64, dark_studio: bool) {
        let Some((title, scalar)) = &self.active_scalar else { return };
        self.colorbar.draw(device, queue, pass, size, dpi, dark_studio, title, scalar);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flow(visible: bool, animated: bool, points: serde_json::Value) -> SimOverlay {
        serde_json::from_value(serde_json::json!({ "id": "flow", "title": "flow", "visible": visible, "polylines": [{ "points_mm": points, "animated": animated }] })).unwrap()
    }

    /// The viewer draws again at rest only while a pulse it draws moves: none for a hidden
    /// overlay, a still path, or a path with no segment long enough to draw.
    #[test]
    fn only_a_shown_pulsing_path_animates() {
        let path = serde_json::json!([[0, 0, 0], [5, 0, 0]]);
        assert!(animates(&[flow(true, true, path.clone())]));
        assert!(animates(&[flow(false, true, path.clone()), flow(true, true, path.clone())]));
        assert!(!animates(&[flow(false, true, path.clone())]), "hidden");
        assert!(!animates(&[flow(true, false, path)]), "still");
        assert!(!animates(&[flow(true, true, serde_json::json!([[1, 2, 3]]))]), "one point");
        assert!(!animates(&[flow(true, true, serde_json::json!([[1, 2, 3], [1, 2, 3]]))]), "no length");
        assert!(!animates(&[]));
    }
}
