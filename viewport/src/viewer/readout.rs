const GW: usize = 5;
const GH: usize = 7;
const MOST: usize = 64;
const SW: u32 = (MOST * (GW + 1) + 1) as u32;
const SH: u32 = GH as u32 + 2;

#[rustfmt::skip]
pub(crate) const FONT: &[(char, [&str; GH])] = &[
    ('0', [" ### ", "#   #", "#  ##", "# # #", "##  #", "#   #", " ### "]),
    ('1', ["  #  ", " ##  ", "  #  ", "  #  ", "  #  ", "  #  ", " ### "]),
    ('2', [" ### ", "#   #", "    #", "   # ", "  #  ", " #   ", "#####"]),
    ('3', [" ### ", "#   #", "    #", "  ## ", "    #", "#   #", " ### "]),
    ('4', ["   # ", "  ## ", " # # ", "#  # ", "#####", "   # ", "   # "]),
    ('5', ["#####", "#    ", "#### ", "    #", "    #", "#   #", " ### "]),
    ('6', [" ### ", "#    ", "#### ", "#   #", "#   #", "#   #", " ### "]),
    ('7', ["#####", "    #", "   # ", "  #  ", "  #  ", "  #  ", "  #  "]),
    ('8', [" ### ", "#   #", "#   #", " ### ", "#   #", "#   #", " ### "]),
    ('9', [" ### ", "#   #", "#   #", " ####", "    #", "    #", " ### "]),
    ('.', ["     ", "     ", "     ", "     ", "     ", " ##  ", " ##  "]),
    ('%', ["##  #", "##  #", "   # ", "  #  ", " #   ", "#  ##", "#  ##"]),
    ('/', ["    #", "    #", "   # ", "  #  ", " #   ", "#    ", "#    "]),
    ('a', ["     ", "     ", " ### ", "    #", " ####", "#   #", " ####"]),
    ('d', ["    #", "    #", " ####", "#   #", "#   #", "#   #", " ####"]),
    ('e', ["     ", "     ", " ### ", "#   #", "#####", "#    ", " ### "]),
    ('f', ["  ## ", " #   ", "###  ", " #   ", " #   ", " #   ", " #   "]),
    ('g', ["     ", " ####", "#   #", "#   #", " ####", "    #", " ### "]),
    ('i', ["  #  ", "     ", " ##  ", "  #  ", "  #  ", "  #  ", " ### "]),
    ('l', [" ##  ", "  #  ", "  #  ", "  #  ", "  #  ", "  #  ", " ### "]),
    ('m', ["     ", "     ", "## # ", "# # #", "# # #", "# # #", "# # #"]),
    ('n', ["     ", "     ", "#### ", "#   #", "#   #", "#   #", "#   #"]),
    ('o', ["     ", "     ", " ### ", "#   #", "#   #", "#   #", " ### "]),
    ('p', ["     ", "#### ", "#   #", "#   #", "#### ", "#    ", "#    "]),
    ('r', ["     ", "     ", "# ## ", "##   ", "#    ", "#    ", "#    "]),
    ('s', ["     ", "     ", " ####", "#    ", " ### ", "    #", "#### "]),
    ('t', [" #   ", " #   ", "###  ", " #   ", " #   ", " #   ", "  ## "]),
    ('w', ["     ", "     ", "#   #", "#   #", "# # #", "# # #", " # # "]),
    ('x', ["     ", "     ", "#   #", " # # ", "  #  ", " # # ", "#   #"]),    ('-', ["     ", "     ", "     ", " ### ", "     ", "     ", "     "]),
    ('_', ["     ", "     ", "     ", "     ", "     ", "     ", "#####"]),
    ('b', ["#    ", "#    ", "#### ", "#   #", "#   #", "#   #", "#### "]),
    ('c', ["     ", "     ", " ####", "#    ", "#    ", "#    ", " ####"]),
    ('h', ["#    ", "#    ", "#### ", "#   #", "#   #", "#   #", "#   #"]),
    ('j', ["   # ", "     ", "  ## ", "   # ", "   # ", "#  # ", " ##  "]),
    ('k', ["#    ", "#    ", "#  # ", "# #  ", "##   ", "# #  ", "#  # "]),
    ('q', ["     ", " ####", "#   #", "#   #", " ####", "    #", "    #"]),
    ('u', ["     ", "     ", "#   #", "#   #", "#   #", "#   #", " ####"]),
    ('v', ["     ", "     ", "#   #", "#   #", "#   #", " # # ", "  #  "]),
    ('y', ["     ", "#   #", "#   #", "#   #", " ####", "    #", " ### "]),
    ('z', ["     ", "     ", "#####", "   # ", "  #  ", " #   ", "#####"]),
    ('(', ["   # ", "  #  ", " #   ", " #   ", " #   ", "  #  ", "   # "]),
    (')', [" #   ", "  #  ", "   # ", "   # ", "   # ", "  #  ", " #   "]),
    (',', ["     ", "     ", "     ", "     ", " ##  ", "  #  ", " #   "]),
    (':', ["     ", " ##  ", " ##  ", "     ", " ##  ", " ##  ", "     "]),
];

pub fn strip(text: &str) -> (Vec<u8>, u32) {
    let mut dots = vec![0u8; (SW * SH) as usize];
    let n = text.chars().count().min(MOST);
    for (k, c) in text.chars().take(MOST).enumerate() {
        let c = c.to_ascii_lowercase();
        let Some((_, rows)) = FONT.iter().find(|g| g.0 == c) else { continue };
        for (y, row) in rows.iter().enumerate() {
            for (x, b) in row.bytes().enumerate() {
                dots[(y + 1) * SW as usize + 1 + k * (GW + 1) + x] = if b == b'#' { 255 } else { 0 };
            }
        }
    }
    (dots, (n * (GW + 1) + 1) as u32)
}

pub const TEXT: &str = "
@group(0) @binding(0) var dots: texture_2d<f32>;
@group(0) @binding(1) var<uniform> place: vec4f; // left, top, pixels a dot, dots used
@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
  return vec4f(f32((i << 1u) & 2u) * 2.0 - 1.0, f32(i & 2u) * 2.0 - 1.0, 0.0, 1.0);
}
@fragment
fn fs(@builtin(position) pos: vec4f) -> @location(0) vec4f {
  let q = vec2i(floor((pos.xy - place.xy) / place.z));
  let size = vec2i(i32(place.w), i32(textureDimensions(dots).y));
  if any(q < vec2i(0)) || any(q >= size) {
    discard;
  }
  let on = textureLoad(dots, q, 0).r;
  // Light letters on a dark plate the picture shows through.
  return mix(vec4f(0.0, 0.0, 0.0, 0.55), vec4f(1.0, 1.0, 1.0, 1.0), on);
}
";

pub struct Readout {
    pipeline: wgpu::RenderPipeline,
    dots: wgpu::Texture,
    place: wgpu::Buffer,
    group: wgpu::BindGroup,
    text: String,
    used: u32,
    line: u32,
}

impl Readout {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat, line: u32) -> Readout {
        let target = wgpu::ColorTargetState { format, blend: Some(wgpu::BlendState::ALPHA_BLENDING), write_mask: wgpu::ColorWrites::ALL };
        let pipeline = crate::viewer::shade::fullscreen(device, "readout", TEXT, target);
        let dots = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("readout"),
            size: wgpu::Extent3d { width: SW, height: SH, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let place = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readout"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&dots.create_view(&Default::default())) },
                wgpu::BindGroupEntry { binding: 1, resource: place.as_entire_binding() },
            ],
        });
        Readout { pipeline, dots, place, group, text: String::from("\0"), used: 0, line }
    }

    pub fn draw(&mut self, queue: &wgpu::Queue, pass: &mut wgpu::RenderPass, text: &str, dot: u32) {
        if text != self.text {
            let (dots, used) = strip(text);
            queue.write_texture(
                self.dots.as_image_copy(),
                &dots,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(SW), rows_per_image: None },
                wgpu::Extent3d { width: SW, height: SH, depth_or_array_layers: 1 },
            );
            self.text = text.into();
            self.used = used;
        }
        let dot = dot.max(1);
        let top = (4 + self.line * (SH + 1)) * dot;
        queue.write_buffer(&self.place, 0, bytemuck::cast_slice(&[4.0 * dot as f32, top as f32, dot as f32, self.used as f32]));
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.group, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_letter_the_program_writes_has_a_shape() {
        for g in FONT {
            assert!(g.1.iter().all(|r| r.len() == GW), "{:?}", g.0);
        }
        for c in "0123456789. ms x % loading real draft plain sum 3/16 incomplete t paused".chars() {
            assert!(c == ' ' || FONT.iter().any(|g| g.0 == c), "no shape for {c:?}");
        }
        for c in "left  (-30.0, 1.2, 2.0) mm item:a".chars() {
            assert!(c == ' ' || FONT.iter().any(|g| g.0 == c), "no shape for {c:?}");
        }
        let (dots, used) = strip("5.8 ms");
        assert_eq!(used, 6 * 6 + 1);
        assert!(dots.iter().filter(|&&d| d == 255).count() > 40);
    }
}
