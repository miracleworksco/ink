// WebGPU per-sample compute pass for scalar field overlays (runs right after shadePass
// and before display/TAA composite so resting multi-sample supersampling and moving TAA
// anti-alias scalar-shaded silhouettes identically to PBR materials with zero edge fringe).

struct ScalarUniform {
  origin: vec4f, // xyz: volume origin_mm; w: min
  step: vec4f,   // xyz: volume step_mm; w: max
  dims: vec4u,   // xyz: volume dims [nx, ny, nz]; w: flags
  info: vec4u,   // x: colormap (0..3); y: sum_at (roomPixels); z: mask_words; w: part_values_len
  blend: vec4f,  // x: opacity; y: center; z: unused; w: unused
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

@group(0) @binding(0) var<uniform> ov: ScalarUniform;
@group(0) @binding(1) var<uniform> cam: Cam;
@group(0) @binding(2) var<uniform> lit: Lit;
@group(0) @binding(3) var<storage, read> seen: array<u32>;
@group(0) @binding(4) var<storage, read> volume: array<u32>;
@group(0) @binding(5) var<storage, read> part_values: array<u32>;
@group(0) @binding(6) var<storage, read> masks: array<u32>;
@group(0) @binding(7) var<storage, read_write> image: array<u32>;
@group(0) @binding(8) var<storage, read_write> prev_sum: array<vec4f>;
@group(0) @binding(9) var<storage, read> veil: array<u32>;

const PI: f32 = 3.14159265;
const WARM: vec3f = vec3f(1.0, 0.95, 0.86);
const UNFINISHED: u32 = 4u;
const VEIL_EXIT: i32 = 1 << 29;
const LAMP_MASK: u32 = 255u;
const AO_SHIFT: u32 = 8u;
const SHADOW: u32 = 2u;
const FLAG_SCALAR: u32 = 1u;
const FLAG_VOLUME: u32 = 2u;
const FLAG_PART_VALS: u32 = 4u;
const FLAG_SCALAR_FILTER: u32 = 8u;
const FLAG_FLUID: u32 = 16u;
const NO_MASK: u32 = 0xffffffffu;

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
    let mid = ov.blend.y;
    if mid > lo && mid < hi {
      if v <= mid {
        return clamp(0.5 * (v - lo) / (mid - lo), 0.0, 0.5);
      }
      return clamp(0.5 + 0.5 * (v - mid) / (hi - mid), 0.5, 1.0);
    }
  }
  return clamp((v - lo) / (hi - lo), 0.0, 1.0);
}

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

fn filter_lighting(p: vec2i, inst: i32, t_hit: f32, n: vec3f) -> vec2f {
  let max_xy = vec2i(max(i32(cam.width) - 1, 0), max(i32(cam.height) - 1, 0));
  var sum_lit = 0.0;
  var sum_occ = 0.0;
  var sum_w = 0.0;
  let t_tol = max(0.35, t_hit * 0.03);
  for (var dy = -2; dy <= 2; dy++) {
    for (var dx = -2; dx <= 2; dx++) {
      let q = clamp(p + vec2i(dx, dy), vec2i(0), max_xy);
      let j = u32(q.y) * cam.width + u32(q.x);
      let fl = seen[8u * j + 6u];
      let ji = bitcast<i32>(seen[8u * j + 4u]);
      if (fl & UNFINISHED) != 0u || ji != inst {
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
  return vec2f(lit_f, occ_f);
}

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
  var diffuse = base * e * (1.0 / PI);

  let shadow_dim = mix(0.84, 1.0, lit_f);
  diffuse *= shadow_dim * (1.0 - occ_f * 0.34);
  diffuse = max(diffuse, base * 0.18);

  let linear_out = lamp * WARM * lit.sun.w + diffuse;
  return curve(linear_out * lit.exposure);
}

fn pack_dithered(shown: vec3f, px: vec2u) -> u32 {
  let grain = fract(52.9829189 * fract(0.06711056 * f32(px.x) + 0.00583715 * f32(px.y)));
  let o = vec3u(clamp(255.0 * shown + grain, vec3f(0.0), vec3f(255.0)));
  return o.x | (o.y << 8u) | (o.z << 16u) | 0xff000000u;
}

@compute @workgroup_size(8, 8)
fn cs(@builtin(global_invocation_id) id: vec3u) {
  if id.x >= cam.width || id.y >= cam.height {
    return;
  }
  let i = id.y * cam.width + id.x;
  let flags = seen[8u * i + 6u];
  if (flags & UNFINISHED) != 0u {
    if lit.sample == 1u {
      prev_sum[i] = vec4f(0.0);
    }
    return;
  }

  var sum_after = vec4f(0.0);
  var acc_prev = vec4f(0.0);
  var base_rgb = vec3f(0.0);
  if lit.sample == 0u {
    let c = image[i];
    base_rgb = vec3f(f32(c & 255u), f32((c >> 8u) & 255u), f32((c >> 16u) & 255u)) / 255.0;
  } else {
    let b = ov.info.y + 4u * i;
    sum_after = vec4f(
      bitcast<f32>(image[b]),
      bitcast<f32>(image[b + 1u]),
      bitcast<f32>(image[b + 2u]),
      bitcast<f32>(image[b + 3u]),
    );
    if lit.sample == 1u {
      base_rgb = sum_after.rgb;
    } else {
      acc_prev = prev_sum[i];
      base_rgb = max(sum_after.rgb - acc_prev.rgb, vec3f(0.0));
    }
  }

  let inst = bitcast<i32>(seen[8u * i + 4u]);
  var sample_rgb = base_rgb;
  var did_scalar = false;
  let ov_flags = ov.dims.w;
  if (ov_flags & FLAG_SCALAR) != 0u {
    let is_fluid = (ov_flags & FLAG_FLUID) != 0u;
    let fx = (2.0 * (f32(id.x) + 0.5) / f32(cam.width) - 1.0) * cam.aspect * cam.scale;
    let fy = (1.0 - 2.0 * (f32(id.y) + 0.5) / f32(cam.height)) * cam.scale;
    let lateral = cam.right.xyz * fx + cam.up.xyz * fy;
    let forward = normalize(cross(cam.up.xyz, cam.right.xyz));
    let d = select(normalize(cam.fwd.xyz + lateral), forward, cam.eye.w > 0.0);
    let origin = (lateral + cam.fwd.xyz - forward) * cam.eye.w;
    let has_slice = any(lit.slice.xyz != vec3f(0.0));

    // Open fluid section cut-plane (internal pipe/manifold cavities or external wakes).
    if has_slice && (ov_flags & FLAG_VOLUME) != 0u {
      let h0 = lit.slice.w + dot(origin, lit.slice.xyz);
      let dn = dot(d, lit.slice.xyz);
      if h0 < 0.0 && dn > 1e-5 {
        let t_slice = -h0 / dn;
        let v_inst = select(-1, bitcast<i32>(veil[8u * i + 7u]), (flags & 1u) != 0u);
        let v_valid = v_inst >= 0;
        let v_exit = v_valid && (v_inst & VEIL_EXIT) != 0;
        let v_t = select(1e30, bitcast<f32>(veil[8u * i + 3u]), v_valid);
        let solid_backed = inst >= 0;
        let backed = solid_backed || (v_valid && !v_exit);
        let t_solid = select(select(1e30, v_t, v_valid), bitcast<f32>(seen[8u * i]), solid_backed);
        var hit_on_cap = v_exit;
        if solid_backed && abs(t_solid - t_slice) < max(0.12, t_slice * 4.0e-3) {
          var gn = vec3f(
            bitcast<f32>(seen[8u * i + 1u]),
            bitcast<f32>(seen[8u * i + 2u]),
            bitcast<f32>(seen[8u * i + 3u]),
          );
          let gnl = length(gn);
          if gnl > 1e-6 {
            gn = gn / gnl;
            gn = select(gn, -gn, dot(gn, d) > 0.0);
            hit_on_cap = hit_on_cap || dot(gn, -lit.slice.xyz) > 0.90;
          }
        }
        if !hit_on_cap && t_slice > 0.0 && t_slice <= t_solid + 0.04 {
          let slice_p = cam.eye.xyz + origin + d * t_slice;
          let s_cut = sample_volume(slice_p, !backed);
          if s_cut.y > 0.5 && (backed || s_cut.z >= 0.42) {
            let tn = normalize_val(s_cut.x);
            let cmap_srgb = colormap_srgb(ov.info.x, tn);
            sample_rgb = mix(base_rgb, cmap_srgb, clamp(ov.blend.x, 0.0, 1.0));
            did_scalar = true;
          }
        }
      }
    }

    if !did_scalar && inst >= 0 {
      if is_fluid && has_slice {
        // Desaturate context solid housing cleanly so all color belongs exclusively to the fluid field.
        let lum = dot(base_rgb, vec3f(0.2126, 0.7152, 0.0722));
        let neutral = vec3f(lum * 0.94, lum * 0.98, lum * 1.03);
        sample_rgb = mix(base_rgb, neutral, 0.80);
        did_scalar = true;
      } else {
        let allowed = (ov_flags & FLAG_SCALAR_FILTER) == 0u || mask_has(0u, u32(inst));
        if allowed {
          let t_hit = bitcast<f32>(seen[8u * i]);
          let rel_hit = origin + d * t_hit;
          let world_p = cam.eye.xyz + rel_hit;
          var n = vec3f(
            bitcast<f32>(seen[8u * i + 1u]),
            bitcast<f32>(seen[8u * i + 2u]),
            bitcast<f32>(seen[8u * i + 3u]),
          );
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
            let filt = filter_lighting(vec2i(id.xy), inst, t_hit, n);
            let scalar_rgb = select(shade_studio_scalar(cmap_srgb, n, -d, filt.x, filt.y), cmap_srgb, on_cap);
            sample_rgb = mix(base_rgb, scalar_rgb, clamp(ov.blend.x, 0.0, 1.0));
            did_scalar = true;
          }
        }
      }
    }
  }

  if lit.sample == 0u {
    if did_scalar {
      image[i] = pack_dithered(sample_rgb, id.xy);
    }
    return;
  }

  let acc = select(sum_after, vec4f(acc_prev.rgb + sample_rgb, sum_after.w), did_scalar);
  prev_sum[i] = acc;
  if did_scalar {
    let b = ov.info.y + 4u * i;
    image[b] = bitcast<u32>(acc.x);
    image[b + 1u] = bitcast<u32>(acc.y);
    image[b + 2u] = bitcast<u32>(acc.z);
    image[b + 3u] = bitcast<u32>(acc.w);
    image[i] = pack_dithered(acc.rgb / max(acc.w, 1.0), id.xy);
  }
}
