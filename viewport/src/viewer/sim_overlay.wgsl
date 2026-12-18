// Screen-space simulation overlay composite (sim_overlay.rs):
// - Primitive 1: 3D trilinear scalar volume & per-part colormaps shaded with the
//   viewport's real `Lit` studio lighting, smooth AO/shadow preservation, Schlick
//   Fresnel specular sheen, lifted dark floor (so cold Inferno fins keep 3D form),
//   and exact hue-preserving ACES tone curve; slice cut caps render flat 1:1.
// - Primitive 3: clean, unfilled screen-space projected witness reticles (never
//   distorted on corners, never falsifying peak data, visible via X-ray even when
//   buried inside occluding housings), encoded by color + ring dash style.

struct OverlayUniform {
  win: vec4f,      // xy: target width, height; z: wants_light (sRGB target); w: studio_dark (0 light, 1 dark)
  seen: vec4f,     // xy: src jitter (px); z: opacity; w: center
  origin: vec4f,   // xyz: volume origin_mm; w: min
  step: vec4f,     // xyz: volume step_mm; w: max
  dims: vec4u,     // xyz: volume dims [nx, ny, nz]; w: flags (bit 0: has_scalar, bit 1: has_volume, bit 2: has_part_vals, bit 3: has_scalar_filter)
  info: vec4u,     // x: colormap (0..3); y: witness_count; z: mask_words; w: part_values_len
}

struct Cam {
  eye: vec4f,
  right: vec4f,
  up: vec4f,
  fwd: vec4f,
  scale: f32,
  aspect: f32,
  width: u32,
  height: u32,
}

struct Lit {
  sun: vec4f,
  sky_e: vec4f,
  centre: vec4f,
  exposure: f32,
  eps: f32,
  flags: u32,
  row: u32,
  solid: u32,
  clear: u32,
  sample: u32,
  spare: u32,
  slice: vec4f,
}

struct WitnessGpu {
  a: vec4f,      // xyz: point a (mm), w: radius_mm
  b: vec4f,      // xyz: point b (mm), w: is_segment (0 or 1)
  color: vec4f,  // xyz: sRGB color, w: unused
  info: vec4u,   // x: severity (0=solid, 1=dashed, 2=dotted), y: mask_offset, z: focused, w: pad
}

@group(0) @binding(0) var<uniform> ov: OverlayUniform;
@group(0) @binding(1) var<uniform> cam: Cam;
@group(0) @binding(2) var<uniform> lit: Lit;
@group(0) @binding(3) var<storage, read> seen: array<u32>;
@group(0) @binding(4) var<storage, read> volume: array<u32>;
@group(0) @binding(5) var<storage, read> part_values: array<u32>;
@group(0) @binding(6) var<storage, read> masks: array<u32>;
@group(0) @binding(7) var<storage, read> witnesses: array<WitnessGpu>;
@group(0) @binding(8) var<storage, read> veil: array<u32>;

const PI: f32 = 3.14159265;
const WARM: vec3f = vec3f(1.0, 0.95, 0.86);
const UNFINISHED: u32 = 4u;
const VEIL_EXIT: i32 = 1 << 29;
const LAMP_MASK: u32 = 255u;
const AO_SHIFT: u32 = 8u;
const SHADOW: u32 = 2u;
const GROUND: u32 = 4u;
const FLAG_SCALAR: u32 = 1u;
const FLAG_VOLUME: u32 = 2u;
const FLAG_PART_VALS: u32 = 4u;
const FLAG_SCALAR_FILTER: u32 = 8u;
const FLAG_FLUID: u32 = 16u;
const NO_MASK: u32 = 0xffffffffu;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
  return vec4f(f32((i << 1u) & 2u) * 2.0 - 1.0, f32(i & 2u) * 2.0 - 1.0, 0.0, 1.0);
}

fn is_finite_bits(bits: u32) -> bool {
  return (bits & 0x7f800000u) != 0x7f800000u;
}

fn mask_has(base: u32, inst: u32) -> bool {
  if base == NO_MASK {
    return true;
  }
  let word = inst >> 5u;
  if word >= ov.info.z {
    return false;
  }
  let idx = base + word;
  return idx < arrayLength(&masks) && (masks[idx] & (1u << (inst & 31u))) != 0u;
}

fn srgb_to_linear(c: vec3f) -> vec3f {
  return select(pow((c + 0.055) / 1.055, vec3f(2.4)), c / 12.92, c <= vec3f(0.04045));
}

fn film(c: vec3f) -> vec3f {
  return clamp(c * (2.51 * c + 0.03) / (c * (2.43 * c + 0.59) + 0.14), vec3f(0.0), vec3f(1.0));
}

fn curve(lin: vec3f) -> vec3f {
  let c = max(lin, vec3f(0.0));
  var x = film(c);
  let peak = max(c.x, max(c.y, c.z));
  x = mix(x, c * (film(vec3f(peak)).x / max(peak, 1e-6)), 0.5);
  return select(1.055 * pow(x, vec3f(1.0 / 2.4)) - 0.055, 12.92 * x, x <= vec3f(0.0031308));
}

fn pow5(x: f32) -> f32 {
  let x2 = x * x;
  return x2 * x2 * x;
}

fn sample_viridis(t: f32) -> vec3f {
  let stops = array<vec3f, 11>(
    vec3f(0.2670, 0.0049, 0.3294),
    vec3f(0.2826, 0.1409, 0.4575),
    vec3f(0.2539, 0.2653, 0.5299),
    vec3f(0.2068, 0.3718, 0.5531),
    vec3f(0.1636, 0.4711, 0.5581),
    vec3f(0.1276, 0.5669, 0.5506),
    vec3f(0.1347, 0.6586, 0.5176),
    vec3f(0.2669, 0.7488, 0.4406),
    vec3f(0.4775, 0.8214, 0.3182),
    vec3f(0.7414, 0.8734, 0.1496),
    vec3f(0.9932, 0.9062, 0.1439),
  );
  let s = clamp(t, 0.0, 1.0) * 10.0;
  let i = min(u32(floor(s)), 9u);
  return mix(stops[i], stops[i + 1u], s - f32(i));
}

fn sample_inferno(t: f32) -> vec3f {
  let stops = array<vec3f, 11>(
    vec3f(0.0015, 0.0005, 0.0139),
    vec3f(0.0874, 0.0446, 0.2248),
    vec3f(0.2582, 0.0386, 0.4064),
    vec3f(0.4163, 0.0902, 0.4329),
    vec3f(0.5783, 0.1480, 0.4044),
    vec3f(0.7357, 0.2159, 0.3302),
    vec3f(0.8650, 0.3168, 0.2261),
    vec3f(0.9545, 0.4687, 0.1190),
    vec3f(0.9876, 0.6453, 0.0399),
    vec3f(0.9644, 0.8439, 0.2734),
    vec3f(0.9884, 0.9984, 0.6449),
  );
  let s = clamp(t, 0.0, 1.0) * 10.0;
  let i = min(u32(floor(s)), 9u);
  return mix(stops[i], stops[i + 1u], s - f32(i));
}

fn sample_coolwarm(t: f32) -> vec3f {
  let stops = array<vec3f, 9>(
    vec3f(0.2298, 0.2987, 0.7537),
    vec3f(0.3827, 0.5060, 0.9163),
    vec3f(0.5529, 0.6902, 0.9961),
    vec3f(0.7222, 0.8141, 0.9765),
    vec3f(0.8654, 0.8654, 0.8654),
    vec3f(0.9592, 0.7686, 0.6784),
    vec3f(0.9570, 0.5961, 0.4784),
    vec3f(0.8706, 0.3765, 0.3020),
    vec3f(0.7057, 0.0156, 0.1502),
  );
  let s = clamp(t, 0.0, 1.0) * 8.0;
  let i = min(u32(floor(s)), 7u);
  return mix(stops[i], stops[i + 1u], s - f32(i));
}

fn sample_turbo(t: f32) -> vec3f {
  let x = clamp(t, 0.0, 1.0);
  let x2 = x * x;
  let x3 = x2 * x;
  let x4 = x2 * x2;
  let x5 = x4 * x;
  let r = 0.13572138 + 4.6153926 * x - 42.66032258 * x2 + 132.13108234 * x3 - 152.94239396 * x4 + 59.28637943 * x5;
  let g = 0.09140261 + 2.19418839 * x + 4.84296658 * x2 - 14.18503333 * x3 + 4.27729857 * x4 + 2.82956604 * x5;
  let b = 0.10667330 + 12.64194608 * x - 60.58204836 * x2 + 110.36276771 * x3 - 89.90310912 * x4 + 27.34824973 * x5;
  return clamp(vec3f(r, g, b), vec3f(0.0), vec3f(1.0));
}

fn colormap_srgb(kind: u32, t: f32) -> vec3f {
  switch kind {
    case 1u: { return sample_inferno(t); }
    case 2u: { return sample_coolwarm(t); }
    case 3u: { return sample_turbo(t); }
    default: { return sample_viridis(t); }
  }
}

fn normalize_val(v: f32) -> f32 {
  let lo = ov.origin.w;
  let hi = ov.step.w;
  if !(hi > lo) {
    return 0.5;
  }
  if ov.info.x == 2u {
    let mid = ov.seen.w;
    if mid > lo && mid < hi {
      if v <= mid {
        return clamp(0.5 * (v - lo) / (mid - lo), 0.0, 0.5);
      }
      return clamp(0.5 + 0.5 * (v - mid) / (hi - mid), 0.5, 1.0);
    }
  }
  return clamp((v - lo) / (hi - lo), 0.0, 1.0);
}

// Boundary-clean trilinear lookup: returns (value, valid, finite_weight_sum).
// Only finite corners contribute, preventing NaN fringes at SDF walls; `sum_w` lets solid
// cut caps reject fluid-volume bleed across a metal-fluid interface while keeping interior caps crisp.
fn sample_volume(world_p: vec3f, strict_bounds: bool) -> vec3f {
  let dims = ov.dims.xyz;
  if dims.x == 0u || dims.y == 0u || dims.z == 0u {
    return vec3f(0.0, 0.0, 0.0);
  }
  let rel = (world_p - ov.origin.xyz) / ov.step.xyz;
  let df = vec3f(dims);
  let pad = select(1.25, 0.0, strict_bounds);
  if any(rel < vec3f(-pad)) || any(rel > df + vec3f(pad)) {
    return vec3f(0.0, 0.0, 0.0);
  }
  let u = clamp(rel - vec3f(0.5), vec3f(0.0), max(df - vec3f(1.0), vec3f(0.0)));
  let i0 = vec3u(floor(u));
  let i1 = min(i0 + vec3u(1u), dims - vec3u(1u));
  let f = select(u - vec3f(i0), vec3f(0.0), dims <= vec3u(1u));

  let nx = dims.x;
  let nxy = dims.x * dims.y;
  var sum_v = 0.0;
  var sum_w = 0.0;
  for (var dz = 0u; dz < 2u; dz++) {
    let wz = select(1.0 - f.z, f.z, dz == 1u);
    let iz = select(i0.z, i1.z, dz == 1u);
    for (var dy = 0u; dy < 2u; dy++) {
      let wy = select(1.0 - f.y, f.y, dy == 1u);
      let iy = select(i0.y, i1.y, dy == 1u);
      for (var dx = 0u; dx < 2u; dx++) {
        let wx = select(1.0 - f.x, f.x, dx == 1u);
        let ix = select(i0.x, i1.x, dx == 1u);
        let idx = ix + nx * iy + nxy * iz;
        if idx < arrayLength(&volume) {
          let bits = volume[idx];
          if is_finite_bits(bits) {
            let w = wx * wy * wz;
            sum_v += bitcast<f32>(bits) * w;
            sum_w += w;
          }
        }
      }
    }
  }
  if sum_w <= 1e-6 {
    return vec3f(0.0, 0.0, 0.0);
  }
  return vec3f(sum_v / sum_w, 1.0, sum_w);
}

// Edge-aware 5x5 bilateral filter of 1-sample shadow & AO words + 3x3 silhouette coverage.
fn filter_lighting_and_cov(p: vec2i, inst: i32, t_hit: f32, n: vec3f) -> vec3f {
  let max_xy = vec2i(max(i32(cam.width) - 1, 0), max(i32(cam.height) - 1, 0));
  var sum_lit = 0.0;
  var sum_occ = 0.0;
  var sum_w = 0.0;
  var cov_num = 0.0;
  var cov_den = 0.0;
  let t_tol = max(0.35, t_hit * 0.03);
  for (var dy = -2; dy <= 2; dy++) {
    for (var dx = -2; dx <= 2; dx++) {
      let q = clamp(p + vec2i(dx, dy), vec2i(0), max_xy);
      let j = u32(q.y) * cam.width + u32(q.x);
      let fl = seen[8u * j + 6u];
      let ji = bitcast<i32>(seen[8u * j + 4u]);
      let j_valid = (fl & UNFINISHED) == 0u && ji >= 0;
      if abs(dx) <= 1 && abs(dy) <= 1 {
        let cw = select(select(0.5, 1.0, dx == 0 || dy == 0), 2.0, dx == 0 && dy == 0);
        cov_den += cw;
        if j_valid {
          cov_num += cw;
        }
      }
      if !j_valid || ji != inst {
        continue;
      }
      let jt = bitcast<f32>(seen[8u * j]);
      if abs(jt - t_hit) > t_tol {
        continue;
      }
      let jn = vec3f(bitcast<f32>(seen[8u * j + 1u]), bitcast<f32>(seen[8u * j + 2u]), bitcast<f32>(seen[8u * j + 3u]));
      let jnl = length(jn);
      if jnl > 1e-6 && abs(dot(n, jn / jnl)) < 0.88 {
        continue;
      }
      let w = exp(-0.22 * f32(dx * dx + dy * dy));
      let sw = seen[8u * j + 7u];
      let direct = sw & LAMP_MASK;
      // (As shade.wgsl: with no shadows drawn no lamp pass ran, and its byte's 0 is no answer.)
      let j_lit = select(1.0, 0.0, (lit.flags & SHADOW) != 0u && (direct == 0u || direct == 3u));
      let j_occ = f32((sw >> AO_SHIFT) & 255u) / 255.0;
      sum_lit += j_lit * w;
      sum_occ += j_occ * w;
      sum_w += w;
    }
  }
  let lit_f = select(1.0, sum_lit / sum_w, sum_w > 1e-5);
  let occ_f = select(0.0, sum_occ / sum_w, sum_w > 1e-5);
  let cov = select(1.0, cov_num / cov_den, cov_den > 1e-5);
  return vec3f(lit_f, occ_f, cov);
}

// Shade a colormap albedo with the viewport's actual `Lit` studio lighting, lifted dark floor
// (so cold Inferno fins and dark-studio undersides keep crisp 3D form), bilateral-filtered
// shadow/AO (zero fin-root speckle), Schlick Fresnel grazing sheen, and exact ACES tone curve.
fn shade_studio_scalar(base_srgb: vec3f, n: vec3f, v: vec3f, lit_f: f32, occ_f: f32) -> vec3f {
  let raw_lin = srgb_to_linear(base_srgb);
  let base = max(raw_lin, vec3f(0.020, 0.020, 0.028));
  let l = lit.sun.xyz;
  let nl = max(dot(n, l), 0.0);
  let nv = max(dot(n, v), 1e-4);

  let rough = 0.58;
  let a = rough * rough;
  let a2 = a * a;
  let f0 = vec3f(0.04);

  var lamp = vec3f(0.0);
  if lit_f > 1e-4 && nl > 0.0 {
    let vl = v + l;
    let hh = dot(vl, vl);
    if hh > 1e-12 {
      let h = vl * inverseSqrt(hh);
      let nh = max(dot(n, h), 0.0);
      let vh = max(dot(v, h), 0.0);
      let q = nh * nh * (a2 - 1.0) + 1.0;
      let D = a2 / (PI * q * q);
      let nl_s = max(nl, 1e-4);
      let Gs = 0.5 / (nl_s * sqrt(a2 + (1.0 - a2) * nv * nv) + nv * sqrt(a2 + (1.0 - a2) * nl_s * nl_s));
      let F = f0 + (vec3f(1.0) - f0) * pow5(1.0 - vh);
      let matte = base * (1.0 / PI) * (vec3f(1.0) - F);
      lamp = (matte + F * (D * Gs) * 0.22) * (nl * lit_f);
    }
  }

  let k = 0.5 + 0.5 * n.z;
  let floor_bounce = max(lit.sky_e.xyz * 0.52, vec3f(0.46) * PI);
  let e = floor_bounce * (1.0 - k) + lit.sky_e.xyz * k;
  // Clean matte-satin shading so every pixel stays faithful to the colormap legend at all viewing angles
  // (zero glancing-angle white Fresnel washout that would turn cold Inferno fins grey).
  var diffuse = base * e * (1.0 / PI);

  let shadow_dim = mix(0.84, 1.0, lit_f);
  diffuse *= shadow_dim * (1.0 - occ_f * 0.34);
  diffuse = max(diffuse, base * 0.18);

  let linear_out = lamp * WARM * lit.sun.w + diffuse;
  return curve(linear_out * lit.exposure);
}

// Project a 3D world point into target window pixel coords (xy) and forward depth (z).
fn project_world(pt: vec3f) -> vec3f {
  let rel = pt - cam.eye.xyz;
  let z = dot(rel, cam.fwd.xyz);
  if z <= 1e-4 {
    return vec3f(-1e6, -1e6, -1.0);
  }
  let ndc_x = dot(rel, cam.right.xyz) / (z * cam.aspect * cam.scale);
  let ndc_y = dot(rel, cam.up.xyz) / (z * cam.scale);
  let sx = (ndc_x * 0.5 + 0.5) * ov.win.x;
  let sy = (0.5 - ndc_y * 0.5) * ov.win.y;
  return vec3f(sx, sy, z);
}

fn is_occluded_at(proj: vec3f, world_pt: vec3f) -> bool {
  let size = vec2f(f32(cam.width), f32(cam.height));
  let q = clamp(vec2i(round(proj.xy * size / ov.win.xy - 0.5 - ov.seen.xy)), vec2i(0), vec2i(max(i32(cam.width) - 1, 0), max(i32(cam.height) - 1, 0)));
  let idx = u32(q.y) * cam.width + u32(q.x);
  if (seen[8u * idx + 6u] & UNFINISHED) != 0u || bitcast<i32>(seen[8u * idx + 4u]) < 0 {
    return false;
  }
  let g_t = bitcast<f32>(seen[8u * idx]);
  let pt_dist = length(world_pt - cam.eye.xyz);
  return pt_dist > g_t * 1.018;
}

// Exact 2D Euclidean pixel distance to the severity-encoded reticle ring:
//   Error (0):   solid continuous circle
//   Warning (1): 8 crisp rounded circular-arc dashes aligned to cardinal & 45° axes
//   Info (2):    12 crisp evenly-spaced circular dots
fn reticle_ring_sdf(severity: u32, delta: vec2f, d_px: f32, r_px: f32) -> f32 {
  if severity == 0u {
    return abs(d_px - r_px);
  }
  let ang = atan2(delta.y, delta.x);
  if severity == 1u {
    let sector = (2.0 * PI) / 8.0;
    let c_ang = round(ang / sector) * sector;
    let half_span = 0.27 * sector;
    let clamped = clamp(ang, c_ang - half_span, c_ang + half_span);
    let arc_pt = vec2f(cos(clamped), sin(clamped)) * r_px;
    return length(delta - arc_pt);
  }
  let sector = (2.0 * PI) / 12.0;
  let c_ang = round(ang / sector) * sector;
  let dot_pt = vec2f(cos(c_ang), sin(c_ang)) * r_px;
  return max(length(delta - dot_pt) - 0.55, 0.0);
}

fn blend_over(dst_rgb: vec3f, dst_a: f32, src_rgb: vec3f, src_a: f32) -> vec4f {
  let out_a = src_a + dst_a * (1.0 - src_a);
  if out_a <= 1e-6 {
    return vec4f(0.0);
  }
  let out_rgb = (src_rgb * src_a + dst_rgb * dst_a * (1.0 - src_a)) / out_a;
  return vec4f(out_rgb, out_a);
}

@fragment
fn fs(@builtin(position) pos: vec4f) -> @location(0) vec4f {
  let size = vec2f(f32(cam.width), f32(cam.height));
  let near = vec2i(round(pos.xy * size / ov.win.xy - 0.5 - ov.seen.xy));
  let p = clamp(near, vec2i(0), vec2i(max(i32(cam.width) - 1, 0), max(i32(cam.height) - 1, 0)));
  let i = u32(p.y) * cam.width + u32(p.x);

  let flags = seen[8u * i + 6u];
  let inst = bitcast<i32>(seen[8u * i + 4u]);
  let valid_hit = (flags & UNFINISHED) == 0u && inst >= 0;

  var out_rgb = vec3f(0.0);
  var out_a = 0.0;

  // 1. Scalar surface / solid cut-cap / anti-aliased open fluid section cut-plane colormap.
  let ov_flags = ov.dims.w;
  if (flags & UNFINISHED) == 0u && (ov_flags & FLAG_SCALAR) != 0u {
    let is_fluid = (ov_flags & FLAG_FLUID) != 0u;
    let has_slice = any(lit.slice.xyz != vec3f(0.0));
    let fx_px = (2.0 * pos.x / max(ov.win.x, 1.0) - 1.0) * cam.aspect * cam.scale;
    let fy_px = (1.0 - 2.0 * pos.y / max(ov.win.y, 1.0)) * cam.scale;
    let d_px = normalize(cam.fwd.xyz + cam.right.xyz * fx_px + cam.up.xyz * fy_px);

    let fx = (2.0 * (f32(p.x) + 0.5) / f32(cam.width) - 1.0) * cam.aspect * cam.scale;
    let fy = (1.0 - 2.0 * (f32(p.y) + 0.5) / f32(cam.height)) * cam.scale;
    let d = normalize(cam.fwd.xyz + cam.right.xyz * fx + cam.up.xyz * fy);

    var fluid_rgb = vec3f(0.0);
    var fluid_cov = 0.0;

    // Intersect active slice plane in open/fluid space (internal pipe/manifold cavities or external wakes).
    // Uses a 3x3 Gaussian cavity coverage filter over `seen` so the cut-plane boundary is smoothly anti-aliased
    // against the machined solid cut cap with zero 1-pixel stair-stepping.
    if has_slice && (ov_flags & FLAG_VOLUME) != 0u {
      let h0 = lit.slice.w;
      let dn_px = dot(d_px, lit.slice.xyz);
      if h0 < 0.0 && dn_px > 1e-5 {
        let t_slice_px = -h0 / dn_px;
        let max_xy = vec2i(max(i32(cam.width) - 1, 0), max(i32(cam.height) - 1, 0));
        var open_w = 0.0;
        var total_w = 0.0;
        var backed_by_wall = false;
        for (var dy = -1; dy <= 1; dy++) {
          for (var dx = -1; dx <= 1; dx++) {
            let q = clamp(p + vec2i(dx, dy), vec2i(0), max_xy);
            let j = u32(q.y) * cam.width + u32(q.x);
            let q_fl = seen[8u * j + 6u];
            let q_inst = bitcast<i32>(seen[8u * j + 4u]);
            let q_finished = (q_fl & UNFINISHED) == 0u;
            let q_valid = q_finished && q_inst >= 0;
            let q_vinst = select(-1, bitcast<i32>(veil[8u * j + 7u]), q_finished && (q_fl & 1u) != 0u);
            let q_vvalid = q_vinst >= 0;
            let q_vexit = q_vvalid && (q_vinst & VEIL_EXIT) != 0;
            let q_vt = select(1e30, bitcast<f32>(veil[8u * j + 3u]), q_vvalid);
            let q_fx = (2.0 * (f32(q.x) + 0.5) / f32(cam.width) - 1.0) * cam.aspect * cam.scale;
            let q_fy = (1.0 - 2.0 * (f32(q.y) + 0.5) / f32(cam.height)) * cam.scale;
            let q_d = normalize(cam.fwd.xyz + cam.right.xyz * q_fx + cam.up.xyz * q_fy);
            let q_dn = dot(q_d, lit.slice.xyz);
            let w = select(select(1.0, 2.0, dx == 0 || dy == 0), 4.0, dx == 0 && dy == 0);
            total_w += w;
            if q_dn > 1e-5 {
              let q_ts = -h0 / q_dn;
              let q_t_solid = select(select(1e30, q_vt, q_vvalid), bitcast<f32>(seen[8u * j]), q_valid);
              var q_on_cap = q_vexit;
              if q_valid && abs(q_t_solid - q_ts) < max(0.12, q_ts * 4.0e-3) {
                var qn = vec3f(
                  bitcast<f32>(seen[8u * j + 1u]),
                  bitcast<f32>(seen[8u * j + 2u]),
                  bitcast<f32>(seen[8u * j + 3u]),
                );
                let qnl = length(qn);
                if qnl > 1e-6 {
                  qn = qn / qnl;
                  qn = select(qn, -qn, dot(qn, q_d) > 0.0);
                  q_on_cap = q_on_cap || dot(qn, -lit.slice.xyz) > 0.90;
                }
              }
              // Any pixel not on a solid or ghosted cut-cap whose ray crosses the slice plane before or at a
              // vertical/curved cavity wall is open fluid cavity -> smooth AA along side walls AND branch tops.
              if !q_on_cap && q_ts > 0.0 && q_ts <= q_t_solid + 0.04 {
                open_w += w;
                if q_valid || q_vvalid {
                  backed_by_wall = true;
                }
              }
            }
          }
        }
        let cov = select(0.0, open_w / total_w, total_w > 1e-5);
        if cov > 0.01 && t_slice_px > 0.0 {
          let slice_p = cam.eye.xyz + d_px * t_slice_px;
          // Inside a bore backed by a solid channel wall, allow boundary-flush lookup up to port faces;
          // over open background air, clamp strictly to the fluid domain bounds so nothing overhangs.
          let s_cut = sample_volume(slice_p, !backed_by_wall);
          if s_cut.y > 0.5 && (backed_by_wall || s_cut.z >= 0.42) {
            let tn = normalize_val(s_cut.x);
            fluid_rgb = colormap_srgb(ov.info.x, tn);
            fluid_cov = cov * clamp(ov.seen.z, 0.0, 1.0);
          }
        }
      }
    }

    if is_fluid && has_slice {
      // For sliced fluid studies, render context solid housing in refined brushed neutral alloy so
      // non-fluid part colors (e.g. default CAD blue) never fight the Viridis/Inferno/Coolwarm data,
      // and blend the anti-aliased fluid cut-plane cleanly across the exact bore silhouette edge.
      if valid_hit {
        let t_hit = bitcast<f32>(seen[8u * i]);
        let rel_hit = d * t_hit;
        var n = vec3f(bitcast<f32>(seen[8u * i + 1u]), bitcast<f32>(seen[8u * i + 2u]), bitcast<f32>(seen[8u * i + 3u]));
        let nl_n = length(n);
        n = select(vec3f(0.0, 0.0, 1.0), n / nl_n, nl_n > 1e-6);
        n = select(n, -n, dot(n, d) > 0.0);
        let filt = filter_lighting_and_cov(p, inst, t_hit, n);
        let solid_rgb = shade_studio_scalar(vec3f(0.65, 0.70, 0.75), n, -d, filt.x, filt.y);
        if fluid_cov > 0.01 {
          out_rgb = mix(solid_rgb, fluid_rgb, fluid_cov);
          out_a = 1.0;
        } else {
          out_rgb = solid_rgb;
          out_a = 0.88;
        }
      } else if fluid_cov > 0.01 {
        out_rgb = fluid_rgb;
        out_a = fluid_cov;
      }
    } else if fluid_cov > 0.5 {
      out_rgb = fluid_rgb;
      out_a = fluid_cov;
    } else if valid_hit {
      let allowed = (ov_flags & FLAG_SCALAR_FILTER) == 0u || mask_has(0u, u32(inst));
      if allowed {
        let t_hit = bitcast<f32>(seen[8u * i]);
        let rel_hit = d * t_hit;
        let world_p = cam.eye.xyz + rel_hit;
        var n = vec3f(bitcast<f32>(seen[8u * i + 1u]), bitcast<f32>(seen[8u * i + 2u]), bitcast<f32>(seen[8u * i + 3u]));
        let nl_n = length(n);
        n = select(vec3f(0.0, 0.0, 1.0), n / nl_n, nl_n > 1e-6);
        n = select(n, -n, dot(n, d) > 0.0);
        let on_cap = has_slice
          && abs(dot(rel_hit, lit.slice.xyz) + lit.slice.w) < max(0.08, t_hit * 3.0e-3)
          && dot(n, -lit.slice.xyz) > 0.96;
        var val = 0.0;
        var has_val = false;
        if (ov_flags & FLAG_VOLUME) != 0u && !(is_fluid && on_cap) {
          let s = sample_volume(world_p, false);
          if s.y > 0.5 && (!on_cap || s.z >= 0.45) {
            val = s.x;
            has_val = true;
          }
        }
        if !has_val && (ov_flags & FLAG_PART_VALS) != 0u && u32(inst) < ov.info.w && u32(inst) < arrayLength(&part_values) {
          let bits = part_values[u32(inst)];
          if is_finite_bits(bits) {
            val = bitcast<f32>(bits);
            has_val = true;
          }
        }
        if has_val {
          let tn = normalize_val(val);
          let cmap_srgb = colormap_srgb(ov.info.x, tn);
          let filt = filter_lighting_and_cov(p, inst, t_hit, n);
          // Cut caps render calibrated 1:1 with the colorbar; outer surfaces preserve smooth studio lighting.
          out_rgb = select(shade_studio_scalar(cmap_srgb, n, -d, filt.x, filt.y), cmap_srgb, on_cap);
          out_a = clamp(ov.seen.z, 0.0, 1.0);
        }
      }
    }
  }

  // 2. Clean unfilled screen-space witness reticles (halo-under-core SDF, consistent across severities).
  let w_count = min(ov.info.y, arrayLength(&witnesses));
  if w_count > 0u {
    let default_outline = select(vec3f(0.07, 0.08, 0.10), vec3f(0.96, 0.97, 0.99), ov.win.w > 0.5);
    for (var k = 0u; k < w_count; k++) {
      let w = witnesses[k];
      let c_mm = select(w.a.xyz, 0.5 * (w.a.xyz + w.b.xyz), w.b.w > 0.5);
      let proj = project_world(c_mm);
      if proj.z <= 0.0 {
        continue;
      }
      // Bright witness colors (e.g. white peak-probe on fluid overlays) always get a crisp dark halo
      // so they maintain >12:1 contrast even over Inferno/Viridis yellow peaks in dark studio.
      let w_lum = dot(w.color.xyz, vec3f(0.2126, 0.7152, 0.0722));
      let outline_rgb = select(default_outline, vec3f(0.06, 0.07, 0.10), w_lum > 0.60);
      let px_mm = max(2.0 * proj.z * cam.scale / max(ov.win.y, 1.0), 1e-4);
      let r_min = select(18.0, 10.5, w.info.x == 2u);
      let r_max = select(34.0, 16.5, w.info.x == 2u);
      let r_px = clamp(w.a.w / px_mm, r_min, r_max);
      let delta = pos.xy - proj.xy;
      let d_px = length(delta);
      if d_px > r_px + 6.0 {
        continue;
      }
      let occluded = is_occluded_at(proj, c_mm);
      let vis = select(0.98, 0.78, occluded);

      // Ring stroke: solid dark/light halo underneath, colored core on top (zero double-struck gap).
      let sdf_px = reticle_ring_sdf(w.info.x, delta, d_px, r_px);
      if sdf_px < 3.8 {
        let halo_a = (1.0 - smoothstep(2.25, 3.35, sdf_px)) * 0.98 * vis;
        if halo_a > 0.005 {
          let b = blend_over(out_rgb, out_a, outline_rgb, halo_a);
          out_rgb = b.xyz; out_a = b.w;
        }
        let core_a = (1.0 - smoothstep(0.95, 1.65, sdf_px)) * vis;
        if core_a > 0.005 {
          let b = blend_over(out_rgb, out_a, w.color.xyz, core_a);
          out_rgb = b.xyz; out_a = b.w;
        }
      }

      // Pinpoint center dot with full halo underneath + colored core on top.
      if d_px < 4.8 {
        let dot_halo = (1.0 - smoothstep(2.7, 3.9, d_px)) * 0.98 * vis;
        if dot_halo > 0.005 {
          let b = blend_over(out_rgb, out_a, outline_rgb, dot_halo);
          out_rgb = b.xyz; out_a = b.w;
        }
        let dot_core = (1.0 - smoothstep(1.4, 2.2, d_px)) * vis;
        if dot_core > 0.005 {
          let b = blend_over(out_rgb, out_a, w.color.xyz, dot_core);
          out_rgb = b.xyz; out_a = b.w;
        }
      }
    }
  }

  if out_a <= 1e-4 {
    discard;
  }

  let light = srgb_to_linear(out_rgb);
  return vec4f(select(out_rgb, light, ov.win.z > 0.5), out_a);
}
