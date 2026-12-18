// Zero-storage-buffer fullscreen hardware-filtered blit from composite texture sub-rect to canvas,
// sharpened where the picture was scaled up (FidelityFX RCAS, robust contrast-adaptive sharpening).

struct Blit {
  uv: vec4f,     // xy = active UV scale (w/texW, h/texH), zw = max safe center UV
  params: vec4f, // xy = one texel in UV (1/texW, 1/texH), z = RCAS strength (0: none), w = 0
}

@group(0) @binding(0) var src_tex: texture_2d<f32>;
@group(0) @binding(1) var src_samp: sampler;
@group(0) @binding(2) var<uniform> blit: Blit;

struct VsOut {
  @builtin(position) pos: vec4f,
  @location(0) uv: vec2f,
}

@vertex
fn vs(@builtin(vertex_index) i: u32) -> VsOut {
  let x = f32((i << 1u) & 2u);
  let y = f32(i & 2u);
  return VsOut(vec4f(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0), vec2f(x, y));
}

// The most a tap may pull against its neighbours (RCAS's limit: 0.25 - 1/16).
const RCAS_LIMIT: f32 = 0.1875;

fn tap(uv: vec2f) -> vec3f {
  return textureSampleLevel(src_tex, src_samp, clamp(uv, vec2f(0.0), blit.uv.zw), 0.0).rgb;
}

fn luma(c: vec3f) -> f32 {
  return dot(c, vec3f(0.5, 1.0, 0.5));
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4f {
  let uv = clamp(in.uv * blit.uv.xy, vec2f(0.0), blit.uv.zw);
  // (Opaque: a history's alpha is its TSR weight, display.wgsl `MAX_ACCUM`.)
  let c = textureSampleLevel(src_tex, src_samp, uv, 0.0).rgb;
  let strength = blit.params.z;
  if strength <= 0.001 {
    return vec4f(c, 1.0);
  }
  // A cross of four neighbours; the negative lobe each pulls with is the most that neither
  // clips the result below 0 nor above 1 where the cross's own extremes are, so it never rings.
  let t = blit.params.xy;
  let n = tap(uv - vec2f(0.0, t.y));
  let s = tap(uv + vec2f(0.0, t.y));
  let e = tap(uv + vec2f(t.x, 0.0));
  let w = tap(uv - vec2f(t.x, 0.0));
  let mn4 = min(min(n, s), min(e, w));
  let mx4 = max(max(n, s), max(e, w));
  let hit_min = min(mn4, c) / max(4.0 * mx4, vec3f(1e-5));
  let hit_max = (vec3f(1.0) - max(mx4, c)) / min(4.0 * mn4 - 4.0, vec3f(-1e-5));
  let lobe_rgb = max(-hit_min, hit_max);
  let lobe = max(-RCAS_LIMIT, min(max(lobe_rgb.r, max(lobe_rgb.g, lobe_rgb.b)), 0.0)) * strength;
  // (Noise: where the centre stands out of an otherwise flat cross, pull less.)
  let ln = luma(n);
  let ls = luma(s);
  let le = luma(e);
  let lw = luma(w);
  let lc = luma(c);
  let range = max(max(max(ln, ls), max(le, lw)), lc) - min(min(min(ln, ls), min(le, lw)), lc);
  let noise = saturate(abs(0.25 * (ln + ls + le + lw) - lc) / max(range, 1e-5));
  let k = lobe * (1.0 - 0.5 * noise);
  let sharp = (c + k * (n + s + e + w)) / (1.0 + 4.0 * k);
  return vec4f(clamp(sharp, vec3f(0.0), vec3f(1.0)), 1.0);
}
