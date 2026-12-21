//! The colorbar drawn only while a scalar field overlay is shown: a vertical ramp in a 1 px frame,
//! rounded `nice_ticks` with a true minus sign (`−`), and 2× supersampled text inked for the studio.

use crate::overlay::{Colormap, ScalarFieldOverlay, colormap_srgb, nice_ticks};

pub const COLORBAR_WGSL: &str = r#"
@group(0) @binding(0) var img: texture_2d<f32>;
@group(0) @binding(1) var<uniform> rect: vec4f; // x0, y0, w, h (physical px)
@group(0) @binding(2) var<uniform> opts: vec4f; // x: wants_light (0 or 1)

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
  return vec4f(f32((i << 1u) & 2u) * 2.0 - 1.0, f32(i & 2u) * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs(@builtin(position) pos: vec4f) -> @location(0) vec4f {
  let q = vec2i(floor(pos.xy - rect.xy));
  let dim = vec2i(textureDimensions(img));
  if any(q < vec2i(0)) || any(q >= dim) {
    discard;
  }
  let c = textureLoad(img, q, 0);
  if c.a <= 1e-4 {
    discard;
  }
  let light = select(pow((c.rgb + 0.055) / 1.055, vec3f(2.4)), c.rgb / 12.92, c.rgb <= vec3f(0.04045));
  return vec4f(select(c.rgb, light, opts.x > 0.5), c.a);
}
"#;

#[derive(Clone, PartialEq)]
struct Key {
    title: String,
    units: String,
    min_bits: u32,
    max_bits: u32,
    center_bits: u32,
    colormap: Colormap,
    dark_studio: bool,
    scale: u32,
}

pub struct Colorbar {
    pipeline: wgpu::RenderPipeline,
    rect_buf: wgpu::Buffer,
    opts_buf: wgpu::Buffer,
    texture: Option<wgpu::Texture>,
    group: Option<wgpu::BindGroup>,
    tex_size: (u32, u32),
    key: Option<Key>,
    wants_light: bool,
}

impl Colorbar {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let target = wgpu::ColorTargetState { format, blend: Some(wgpu::BlendState::ALPHA_BLENDING), write_mask: wgpu::ColorWrites::ALL };
        let pipeline = crate::viewer::shade::fullscreen(device, "colorbar", COLORBAR_WGSL, target);
        let rect_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("colorbar rect"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let opts_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("colorbar opts"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self { pipeline, rect_buf, opts_buf, texture: None, group: None, tex_size: (0, 0), key: None, wants_light: format.is_srgb() }
    }

    pub fn bytes(&self) -> u64 {
        4 * u64::from(self.tex_size.0) * u64::from(self.tex_size.1)
    }

    pub fn clear(&mut self) {
        self.texture = None;
        self.group = None;
        self.tex_size = (0, 0);
        self.key = None;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass,
        (win_w, win_h): (u32, u32),
        dpi: f64,
        dark_studio: bool,
        title: &str,
        scalar: &ScalarFieldOverlay,
    ) {
        // Scale cleanly for high-resolution snapshots (e.g. 1600x1000 -> scale 2) as well as HiDPI displays.
        let scale = (dpi.round() as u32).max(win_h / 450).clamp(1, 3);
        let center = scalar.effective_center();
        let key = Key {
            title: title.to_string(),
            units: scalar.units.clone(),
            min_bits: scalar.min.to_bits(),
            max_bits: scalar.max.to_bits(),
            center_bits: center.to_bits(),
            colormap: scalar.colormap,
            dark_studio,
            scale,
        };
        if self.key.as_ref() != Some(&key) || self.group.is_none() {
            let (rgba, w, h) = rasterize_colorbar(title, scalar, dark_studio, scale);
            let tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("colorbar"),
                size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            queue.write_texture(
                tex.as_image_copy(),
                &rgba,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4 * w), rows_per_image: None },
                wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            );
            let view = tex.create_view(&Default::default());
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("colorbar"),
                layout: &self.pipeline.get_bind_group_layout(0),
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) },
                    wgpu::BindGroupEntry { binding: 1, resource: self.rect_buf.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 2, resource: self.opts_buf.as_entire_binding() },
                ],
            });
            self.texture = Some(tex);
            self.group = Some(group);
            self.tex_size = (w, h);
            self.key = Some(key);
        }

        let (tw, th) = self.tex_size;
        let margin = 16 * scale;
        let x0 = win_w.saturating_sub(tw + margin) as f32;
        let y0 = win_h.saturating_sub(th + margin) as f32;
        queue.write_buffer(&self.rect_buf, 0, bytemuck::cast_slice(&[x0, y0, tw as f32, th as f32]));
        queue.write_buffer(&self.opts_buf, 0, bytemuck::cast_slice(&[u32::from(self.wants_light) as f32, 0.0, 0.0, 0.0]));
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, self.group.as_ref().unwrap(), &[]);
        pass.draw(0..3, 0..1);
    }
}

/// An overlay's title and units are cut to this many characters: at scale 3 that keeps the texture
/// under 2048 px wide (every GPU's least 2D limit) however long the text given.
const MOST_HEADING_CHARS: usize = 96;

/// Pure-CPU anti-aliased rasterizer for the scientific colorbar (2× supersampled typography).
pub fn rasterize_colorbar(title: &str, scalar: &ScalarFieldOverlay, dark_studio: bool, scale: u32) -> (Vec<u8>, u32, u32) {
    let s = scale.clamp(1, 3) as usize;
    let heading = if scalar.units.trim().is_empty() { title.trim().to_string() } else { format!("{} ({})", title.trim(), scalar.units.trim()) };
    let heading: String = heading.chars().take(MOST_HEADING_CHARS).collect();
    let center = scalar.effective_center();
    let ticks = nice_ticks(scalar.min, scalar.max, scalar.colormap, center, 5);

    // Logical dimensions at `s` (bar 9*s × 126*s, e.g. 18×252 at 1600×1000).
    let bar_w = 9 * s;
    let bar_h = 126 * s;
    let tick_gap = 5 * s;
    let tick_mark = 3 * s;
    let pad = 6 * s;
    // Font cell: 5.5*s advance, 9*s line height -> crisp ~14 px cap height at 1600×1000 (s=2).
    let adv_hi = 11 * s; // in 2× supersampled pixels
    let line_hi = 18 * s;
    let char_h = line_hi / 2;
    let header_h = if heading.is_empty() { 0 } else { char_h + 6 * s };

    let text_w_px = |text: &str| (text.chars().count() * adv_hi).div_ceil(2);
    let max_tick_w = ticks.iter().map(|(_, l)| text_w_px(l)).max().unwrap_or(12);
    let header_w = text_w_px(&heading);
    let body_w = max_tick_w + tick_gap + tick_mark + bar_w;
    let w = (body_w.max(header_w) + 2 * pad).max(40);
    let h = header_h + bar_h + 2 * pad;

    let mut buf = vec![0u8; w * h * 4];
    let ink: [u8; 3] = if dark_studio { [232, 236, 242] } else { [20, 24, 30] };
    // Crisp hairline frame visible against both bright yellow on Lightbox and dark purple on Dark studio.
    let frame: [u8; 4] = if dark_studio { [255, 255, 255, 112] } else { [20, 24, 30, 112] };

    let bar_x = w - pad - bar_w;
    let bar_y = pad + header_h;

    // 1. Heading (right-aligned cleanly over ramp + labels).
    if !heading.is_empty() {
        let hx = w.saturating_sub(pad + header_w);
        draw_text_aa(&mut buf, w, h, (hx, pad), &heading, s, ink);
    }

    // 2. Gradient bar (top = max -> t = 1, bottom = min -> t = 0).
    for dy in 0..bar_h {
        let t = 1.0 - (dy as f32 / (bar_h.saturating_sub(1)).max(1) as f32);
        let c = colormap_srgb(scalar.colormap, t);
        let rgb = [to_u8(c[0]), to_u8(c[1]), to_u8(c[2])];
        for dx in 0..bar_w {
            put_px(&mut buf, w, h, bar_x + dx, bar_y + dy, [rgb[0], rgb[1], rgb[2], 255]);
        }
    }

    // 3. Crisp 1 px hairline frame around the ramp.
    for dx in 0..bar_w {
        blend_px(&mut buf, w, h, bar_x + dx, bar_y, frame);
        blend_px(&mut buf, w, h, bar_x + dx, bar_y + bar_h - 1, frame);
    }
    for dy in 0..bar_h {
        blend_px(&mut buf, w, h, bar_x, bar_y + dy, frame);
        blend_px(&mut buf, w, h, bar_x + bar_w - 1, bar_y + dy, frame);
    }

    // 4. Rounded deduplicated ticks with true minus sign (`−`), right-aligned beside the ramp.
    let mut last_y: Option<usize> = None;
    for (t, label) in ticks.iter().rev() {
        let ty = bar_y + ((1.0 - t.clamp(0.0, 1.0)) * (bar_h - 1) as f32).round() as usize;
        if let Some(py) = last_y
            && ty.abs_diff(py) < char_h + 2 * s
        {
            continue;
        }
        last_y = Some(ty);
        for dx in 0..tick_mark {
            blend_px(&mut buf, w, h, bar_x.saturating_sub(dx + 1), ty, [ink[0], ink[1], ink[2], 215]);
            if s >= 2 && ty + 1 < h {
                blend_px(&mut buf, w, h, bar_x.saturating_sub(dx + 1), ty + 1, [ink[0], ink[1], ink[2], 140]);
            }
        }
        let lw = text_w_px(label);
        let lx = bar_x.saturating_sub(tick_mark + tick_gap + lw);
        // Align visual cap-height center (row 3.5 of 7) with tick mark y.
        let ly = ty.saturating_sub((char_h * 4) / 10).min(h.saturating_sub(char_h));
        draw_text_aa(&mut buf, w, h, (lx, ly), label, s, ink);
    }

    (buf, w as u32, h as u32)
}

fn to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn put_px(buf: &mut [u8], w: usize, h: usize, x: usize, y: usize, rgba: [u8; 4]) {
    if x < w && y < h {
        let i = (y * w + x) * 4;
        buf[i..i + 4].copy_from_slice(&rgba);
    }
}

fn blend_px(buf: &mut [u8], w: usize, h: usize, x: usize, y: usize, src: [u8; 4]) {
    if x >= w || y >= h || src[3] == 0 {
        return;
    }
    let i = (y * w + x) * 4;
    let sa = f32::from(src[3]) / 255.0;
    let da = f32::from(buf[i + 3]) / 255.0;
    let oa = sa + da * (1.0 - sa);
    if oa <= 1e-6 {
        return;
    }
    for k in 0..3 {
        let c = (f32::from(src[k]) * sa + f32::from(buf[i + k]) * da * (1.0 - sa)) / oa;
        buf[i + k] = c.clamp(0.0, 255.0).round() as u8;
    }
    buf[i + 3] = (oa * 255.0).clamp(0.0, 255.0).round() as u8;
}

/// Draw crisp anti-aliased text by rasterizing clean vector-like strokes on a 2× supersampled
/// alpha mask with true lowercase descenders (`g, j, p, q, y`) and box-filtering down.
fn draw_text_aa(buf: &mut [u8], w: usize, h: usize, (x0, y0): (usize, usize), text: &str, s: usize, fg: [u8; 3]) {
    let adv = 11 * s;
    let cell_h = 18 * s;
    let mask_w = (text.chars().count() * adv + 4 * s).max(1);
    let mask_h = cell_h + 4 * s;
    let mut mask = vec![0u8; mask_w * mask_h];

    // Crisp stroke thickness in 2× supersampled grid units so downsampled stems stay razor sharp.
    let dot_w = (2 * s).max(2);
    let step_x = ((7 * s) / 4).max(2);
    let step_y = (2 * s).max(2);

    for (ci, ch) in text.chars().enumerate() {
        let Some((rows, y_off)) = glyph(ch) else { continue };
        let gx = ci * adv + s;
        let gy = (y_off as usize) * step_y + s;
        for (ry, row) in rows.iter().enumerate() {
            let bytes = row.as_bytes();
            for (rx, &b) in bytes.iter().enumerate() {
                if b != b'#' {
                    continue;
                }
                let cx = gx + rx * step_x;
                let cy = gy + ry * step_y;
                fill_circle_mask(&mut mask, mask_w, mask_h, cx + dot_w / 2, cy + dot_w / 2, (dot_w as f32) * 0.46);
                if rx + 1 < bytes.len() && bytes[rx + 1] == b'#' {
                    fill_circle_mask(&mut mask, mask_w, mask_h, cx + step_x, cy + dot_w / 2, (dot_w as f32) * 0.44);
                }
                if ry + 1 < rows.len() && rows[ry + 1].as_bytes()[rx] == b'#' {
                    fill_circle_mask(&mut mask, mask_w, mask_h, cx + dot_w / 2, cy + step_y, (dot_w as f32) * 0.44);
                }
                if rx + 1 < bytes.len() && ry + 1 < rows.len() && rows[ry + 1].as_bytes()[rx + 1] == b'#' {
                    fill_circle_mask(&mut mask, mask_w, mask_h, cx + step_x, cy + step_y, (dot_w as f32) * 0.38);
                }
                if rx > 0 && ry + 1 < rows.len() && rows[ry + 1].as_bytes()[rx - 1] == b'#' {
                    fill_circle_mask(&mut mask, mask_w, mask_h, cx, cy + step_y, (dot_w as f32) * 0.38);
                }
            }
        }
    }

    // 2× box-filter downsample with mild gamma-sharpening for crisp readable stems.
    let out_w = mask_w / 2;
    let out_h = mask_h / 2;
    for oy in 0..out_h {
        for ox in 0..out_w {
            let sum = u32::from(mask[(2 * oy) * mask_w + (2 * ox)])
                + u32::from(mask[(2 * oy) * mask_w + (2 * ox + 1)])
                + u32::from(mask[(2 * oy + 1) * mask_w + (2 * ox)])
                + u32::from(mask[(2 * oy + 1) * mask_w + (2 * ox + 1)]);
            let t = (sum as f32) / (4.0 * 255.0);
            let sharp = (t * 1.18).clamp(0.0, 1.0);
            let a = (sharp * 255.0).round() as u8;
            if a > 0 {
                blend_px(buf, w, h, x0 + ox, y0 + oy, [fg[0], fg[1], fg[2], a]);
            }
        }
    }
}

fn fill_circle_mask(mask: &mut [u8], w: usize, h: usize, cx: usize, cy: usize, r: f32) {
    let ri = r.ceil() as isize;
    for dy in -ri..=ri {
        let ny = cy as isize + dy;
        if ny < 0 || ny >= h as isize {
            continue;
        }
        for dx in -ri..=ri {
            let nx = cx as isize + dx;
            if nx < 0 || nx >= w as isize {
                continue;
            }
            let d = ((dx * dx + dy * dy) as f32).sqrt();
            if d <= r + 0.6 {
                let cov = ((r + 0.6 - d) / 1.1).clamp(0.0, 1.0);
                let val = (cov * 255.0).round() as u8;
                let idx = ny as usize * w + nx as usize;
                if val > mask[idx] {
                    mask[idx] = val;
                }
            }
        }
    }
}

/// Returns `(7-row glyph bitmap, vertical row offset)` so lowercase descenders (`g, j, p, q, y`)
/// properly drop below the baseline instead of riding up into cap height.
#[rustfmt::skip]
fn glyph(ch: char) -> Option<([&'static str; 7], u8)> {
    Some(match ch {
        '-' | '\u{2212}' | '—' => (["     ", "     ", "     ", "#####", "     ", "     ", "     "], 0),
        '°' => ([" ##  ", "#  # ", " ##  ", "     ", "     ", "     ", "     "], 0),
        '²' => ([" ##  ", "   # ", "  #  ", " ### ", "     ", "     ", "     "], 0),
        '³' => ([" ##  ", "   # ", "  #  ", "   # ", " ##  ", "     ", "     "], 0),
        'A' => ([" ### ", "#   #", "#   #", "#####", "#   #", "#   #", "#   #"], 0),
        'B' => (["#### ", "#   #", "#   #", "#### ", "#   #", "#   #", "#### "], 0),
        'C' => ([" ### ", "#   #", "#    ", "#    ", "#    ", "#   #", " ### "], 0),
        'D' => (["#### ", "#   #", "#   #", "#   #", "#   #", "#   #", "#### "], 0),
        'E' => (["#####", "#    ", "#    ", "#### ", "#    ", "#    ", "#####"], 0),
        'F' => (["#####", "#    ", "#    ", "#### ", "#    ", "#    ", "#    "], 0),
        'G' => ([" ### ", "#   #", "#    ", "# ###", "#   #", "#   #", " ####"], 0),
        'H' => (["#   #", "#   #", "#   #", "#####", "#   #", "#   #", "#   #"], 0),
        'I' => ([" ### ", "  #  ", "  #  ", "  #  ", "  #  ", "  #  ", " ### "], 0),
        'J' => (["  ###", "   # ", "   # ", "   # ", "#  # ", "#  # ", " ##  "], 0),
        'K' => (["#   #", "#  # ", "# #  ", "##   ", "# #  ", "#  # ", "#   #"], 0),
        'L' => (["#    ", "#    ", "#    ", "#    ", "#    ", "#    ", "#####"], 0),
        'M' => (["#   #", "## ##", "# # #", "#   #", "#   #", "#   #", "#   #"], 0),
        'N' => (["#   #", "##  #", "# # #", "#  ##", "#   #", "#   #", "#   #"], 0),
        'O' => ([" ### ", "#   #", "#   #", "#   #", "#   #", "#   #", " ### "], 0),
        'P' => (["#### ", "#   #", "#   #", "#### ", "#    ", "#    ", "#    "], 0),
        'Q' => ([" ### ", "#   #", "#   #", "#   #", "# # #", "#  # ", " ## #"], 0),
        'R' => (["#### ", "#   #", "#   #", "#### ", "# #  ", "#  # ", "#   #"], 0),
        'S' => ([" ####", "#    ", "#    ", " ### ", "    #", "    #", "#### "], 0),
        'T' => (["#####", "  #  ", "  #  ", "  #  ", "  #  ", "  #  ", "  #  "], 0),
        'U' => (["#   #", "#   #", "#   #", "#   #", "#   #", "#   #", " ### "], 0),
        'V' => (["#   #", "#   #", "#   #", " # # ", " # # ", " # # ", "  #  "], 0),
        'W' => (["#   #", "#   #", "#   #", "#   #", "# # #", "## ##", "#   #"], 0),
        'X' => (["#   #", "#   #", " # # ", "  #  ", " # # ", "#   #", "#   #"], 0),
        'Y' => (["#   #", "#   #", " # # ", "  #  ", "  #  ", "  #  ", "  #  "], 0),
        'Z' => (["#####", "    #", "   # ", "  #  ", " #   ", "#    ", "#####"], 0),
        'g' => ([" ####", "#   #", "#   #", " ####", "    #", "    #", " ### "], 2),
        'j' => (["   # ", "     ", "  ## ", "   # ", "   # ", "#  # ", " ##  "], 2),
        'p' => (["#### ", "#   #", "#   #", "#### ", "#    ", "#    ", "#    "], 2),
        'q' => ([" ####", "#   #", "#   #", " ####", "    #", "    #", "    #"], 2),
        'y' => (["#   #", "#   #", "#   #", " ####", "    #", "    #", " ### "], 2),
        // Gaps, as they have always been here.
        ',' | '_' => return None,
        // The rest are the corner readout's (readout.rs `FONT`).
        _ => return crate::viewer::readout::FONT.iter().find(|g| g.0 == ch).map(|g| (g.1, 0)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn temperature() -> ScalarFieldOverlay {
        ScalarFieldOverlay {
            units: "°C".into(),
            min: 47.8,
            max: 52.3,
            center: None,
            colormap: Colormap::Inferno,
            opacity: 1.0,
            volume: None,
            part_values: BTreeMap::new(),
            part_filter: vec![],
            fluid: false,
        }
    }

    #[test]
    fn colorbar_rasterizes_with_visible_gradient_and_text() {
        let (rgba, w, h) = rasterize_colorbar("Temperature", &temperature(), false, 2);
        assert_eq!(rgba.len(), (w * h * 4) as usize);
        let opaque = rgba.as_chunks::<4>().0.iter().filter(|p| p[3] > 200).count();
        assert!(opaque > 4000, "expected crisp ramp + anti-aliased typography pixels, got {opaque}");
    }

    #[test]
    fn a_long_title_keeps_the_colorbar_within_every_gpus_texture_limit() {
        let (rgba, w, h) = rasterize_colorbar(&"T".repeat(1000), &temperature(), false, 3);
        assert_eq!(rgba.len(), (w * h * 4) as usize);
        assert!(w <= 2048, "a {w} px wide colorbar");
        let no_units = ScalarFieldOverlay { units: String::new(), ..temperature() };
        let (_, cut_w, cut_h) = rasterize_colorbar(&"T".repeat(MOST_HEADING_CHARS), &no_units, false, 3);
        assert_eq!((w, h), (cut_w, cut_h), "the heading is cut, not the picture scaled");
    }
}
