// Procedural HDR Studio Softbox IBL generator (prefiltered GGX mip levels).
// Shared single source of truth for native Vulkan/Metal (lit/studio.rs) and WebGPU (web/src/studio.ts).
// Renders the studio environment (z-up) into the six faces of an rgba16float
// cubemap (one array layer a face), a roughness a mip level.

struct EnvParams {
  width: u32,
  height: u32,
  preset: u32,     // 0: Lightbox, 1: Dark Studio, 2: Workshop
  rough_bits: u32, // bitcast f32 roughness for this mip
}

@group(0) @binding(0) var<uniform> params: EnvParams;
@group(0) @binding(1) var out_env: texture_storage_2d_array<rgba16float, write>;

const PI: f32 = 3.14159265;
const TAU: f32 = 6.28318530;

// Soft-edged rectangular studio softbox in spherical coordinates (az, el in rad)
fn softbox(d: vec3f, center_az: f32, center_el: f32, half_az: f32, half_el: f32, feather: f32) -> f32 {
  let az = atan2(d.y, d.x);
  let el = asin(clamp(d.z, -1.0, 1.0));
  var da = az - center_az;
  if da > PI { da -= TAU; }
  if da < -PI { da += TAU; }
  let de = el - center_el;
  let wx = 1.0 - smoothstep(half_az - feather, half_az + feather, abs(da));
  let wy = 1.0 - smoothstep(half_el - feather, half_el + feather, abs(de));
  return wx * wy;
}

// Overhead rectangular ceiling softbox projected onto z > 0 plane
fn overhead_box(d: vec3f, cx: f32, cy: f32, hx: f32, hy: f32, feather: f32) -> f32 {
  if d.z <= 0.08 {
    return 0.0;
  }
  let p = d.xy / d.z;
  let wx = 1.0 - smoothstep(hx - feather, hx + feather, abs(p.x - cx));
  let wy = 1.0 - smoothstep(hy - feather, hy + feather, abs(p.y - cy));
  return wx * wy;
}

// A crisp bright band just above the horizon all the way round (a cyclorama's
// lit sweep): the specular horizon line along every cylinder, fillet, and chamfer
// that reads unmistakably as machined metal.
fn horizon_line(d: vec3f) -> f32 {
  let el = asin(clamp(d.z, -1.0, 1.0));
  return 1.0 - smoothstep(0.015, 0.048, abs(el - 0.05));
}

// The floor's own bounce below the horizon: brightest where it meets the sweep,
// gently darker straight down while preserving form on undersides.
fn floor_bounce(d: vec3f) -> f32 {
  return 0.85 + 0.85 * exp(6.0 * min(d.z, 0.0));
}

fn eval_studio(d: vec3f, preset: u32) -> vec3f {
  // 0 = Lightbox (bright industrial product cyclorama, tall vertical & lower-horizon light cards + focused contrast flags)
  // 1 = Dark Studio (moody dark sweep, high-contrast vertical metallic light strips + dual cool rim strips)
  // 2 = Workshop (warm neutral daylight softboxes + balanced bench bounce)
  if preset == 1u {
    // Dark Studio
    var c = mix(vec3f(0.05, 0.06, 0.08), vec3f(0.11, 0.13, 0.17), clamp(d.z * 0.5 + 0.5, 0.0, 1.0));
    if d.z < 0.0 {
      c = vec3f(0.055, 0.062, 0.075) * floor_bounce(d);
    }
    // Overhead long studio light bar
    c += vec3f(5.2, 5.15, 5.05) * overhead_box(d, 0.0, 0.15, 0.95, 0.34, 0.14);
    // Tall warm key strip spanning across the horizon so vertical metal faces catch a bright gradient
    c += vec3f(4.4, 4.15, 3.80) * softbox(d, -1.80, 0.24, 0.32, 0.44, 0.10);
    // Cool crisp rim strip (back-right, tall vertical)
    c += vec3f(3.6, 4.2, 5.2) * softbox(d, 0.90, 0.34, 0.16, 0.44, 0.06);
    // Secondary low vertical bounce strip (front-right, below horizon for iso vertical walls)
    c += vec3f(1.45, 1.55, 1.75) * softbox(d, 0.42, -0.14, 0.34, 0.26, 0.10);
    // Second cool rim strip (back-left): both silhouette edges catch a crisp metallic line
    c += vec3f(2.4, 2.8, 3.4) * softbox(d, 2.45, 0.32, 0.14, 0.44, 0.06);
    c += vec3f(0.65, 0.72, 0.86) * horizon_line(d);
    return c;
  }

  if preset == 2u {
    // Neutral Workshop
    var c: vec3f;
    if d.z < 0.0 {
      c = vec3f(0.42, 0.41, 0.39) * floor_bounce(d);
    } else {
      let h = pow(1.0 - d.z, 2.8);
      c = mix(vec3f(0.46, 0.48, 0.52), vec3f(0.76, 0.73, 0.68), h);
    }
    // Focused negative-fill contrast flags (between softboxes so vertical walls stay luminous)
    let neg1 = softbox(d, -0.35, 0.12, 0.24, 0.22, 0.10);
    let neg2 = softbox(d, 1.65, 0.12, 0.24, 0.22, 0.10);
    c *= 1.0 - 0.48 * max(neg1, neg2);
    // Overhead warm-white skylight panel
    c += vec3f(4.2, 4.05, 3.85) * overhead_box(d, -0.1, 0.1, 1.1, 0.65, 0.22);
    // Tall warm side window key spanning across the horizon
    c += vec3f(3.6, 3.45, 3.20) * softbox(d, -1.75, 0.22, 0.40, 0.46, 0.12);
    // Lower-horizon bounce fill card (front-right) for isometric vertical metal faces
    c += vec3f(1.55, 1.58, 1.64) * softbox(d, 0.45, -0.16, 0.52, 0.32, 0.14);
    // Cool opposite rim/fill strip
    c += vec3f(2.2, 2.4, 2.8) * softbox(d, 1.10, 0.36, 0.22, 0.40, 0.09);
    c += vec3f(1.15, 1.12, 1.05) * horizon_line(d);
    return c;
  }

  // Preset 0: Lightbox (Apple/KeyShot-style industrial product cyclorama)
  var c: vec3f;
  if d.z < 0.0 {
    // Balanced luminous sweep / table bounce so vertical aluminum faces read as crisp silver, not dark grey or washed-out white
    c = vec3f(0.38, 0.40, 0.43) * floor_bounce(d);
  } else {
    let h = pow(1.0 - d.z, 2.8);
    c = mix(vec3f(0.42, 0.45, 0.50), vec3f(0.80, 0.82, 0.85), h);
  }
  // Focused negative-fill studio flags placed between light cards so curved & chamfered metals
  // display crisp dark-to-bright machined banding without blacking out flat vertical walls.
  let neg1 = softbox(d, -0.35, 0.08, 0.24, 0.26, 0.10);
  let neg2 = softbox(d, -2.90, 0.08, 0.24, 0.26, 0.10);
  let neg3 = softbox(d, 1.65, 0.08, 0.22, 0.24, 0.10);
  c *= 1.0 - 0.60 * max(neg1, max(neg2, neg3));
  // Crisp overhead main softbox
  c += vec3f(4.6, 4.65, 4.75) * overhead_box(d, 0.0, 0.08, 1.05, 0.48, 0.16);
  // Tall front-left key softbox spanning below and above the horizon (-15 deg to +38 deg)
  c += vec3f(3.80, 3.72, 3.60) * softbox(d, -1.75, 0.20, 0.40, 0.46, 0.13);
  // Front-right lower-horizon bounce card (mid-silver fill for isometric vertical faces at R.z ~ -0.45)
  c += vec3f(1.25, 1.30, 1.38) * softbox(d, 0.48, -0.18, 0.44, 0.30, 0.14);
  // Back-left lower-horizon bounce card (keeps vertical faces luminous from rear/left orbits)
  c += vec3f(1.15, 1.20, 1.28) * softbox(d, 2.35, -0.16, 0.42, 0.28, 0.14);
  // Crisp cool rim strips on opposite back corners for sharp silver edge definition
  c += vec3f(3.5, 3.9, 4.6) * softbox(d, 1.00, 0.36, 0.18, 0.42, 0.07);
  c += vec3f(2.5, 2.8, 3.4) * softbox(d, 2.55, 0.34, 0.16, 0.38, 0.07);
  c += vec3f(1.25, 1.28, 1.33) * horizon_line(d);
  return c;
}

// The direction a cubemap lookup sends to texel (u, v) (each -1..1, u along
// a row, v down the rows) of face `face` (+X, -X, +Y, -Y, +Z, -Z): the
// inverse of the Vulkan / WebGPU / Metal face selection (major axis ma, then
// u = sc / |ma|, v = tc / |ma|), so `textureSampleLevel(env, samp, d, lod)`
// reads back what was written for `d`, whatever way is up.
fn cube_dir(face: u32, u: f32, v: f32) -> vec3f {
  switch face {
    case 0u: { return normalize(vec3f(1.0, -v, -u)); }
    case 1u: { return normalize(vec3f(-1.0, -v, u)); }
    case 2u: { return normalize(vec3f(u, 1.0, v)); }
    case 3u: { return normalize(vec3f(u, -1.0, -v)); }
    case 4u: { return normalize(vec3f(u, -v, 1.0)); }
    default: { return normalize(vec3f(-u, -v, -1.0)); }
  }
}

fn radical_inverse(bits_in: u32) -> f32 {
  var bits = bits_in;
  bits = (bits << 16u) | (bits >> 16u);
  bits = ((bits & 0x55555555u) << 1u) | ((bits & 0xAAAAAAAAu) >> 1u);
  bits = ((bits & 0x33333333u) << 2u) | ((bits & 0xCCCCCCCCu) >> 2u);
  bits = ((bits & 0x0F0F0F0Fu) << 4u) | ((bits & 0xF0F0F0F0u) >> 4u);
  bits = ((bits & 0x00FF00FFu) << 8u) | ((bits & 0xFF00FF00u) >> 8u);
  return f32(bits) * 2.3283064365386963e-10;
}

@compute @workgroup_size(8, 8)
fn build_env(@builtin(global_invocation_id) id: vec3u) {
  if id.x >= params.width || id.y >= params.height || id.z >= 6u {
    return;
  }
  let uv = (vec2f(id.xy) + 0.5) / vec2f(f32(params.width), f32(params.height)) * 2.0 - 1.0;
  let n = cube_dir(id.z, uv.x, uv.y);
  let rough = bitcast<f32>(params.rough_bits);

  if rough <= 0.02 {
    let col = eval_studio(n, params.preset);
    textureStore(out_env, vec2i(id.xy), i32(id.z), vec4f(col, 1.0));
    return;
  }

  let up = select(vec3f(0.0, 0.0, 1.0), vec3f(1.0, 0.0, 0.0), abs(n.z) > 0.99);
  let tangent = normalize(cross(up, n));
  let bitangent = cross(n, tangent);

  let a = rough * rough;
  let a2 = a * a;
  let samples = 256u;
  var acc = vec3f(0.0);
  var wsum = 0.0;

  for (var i = 0u; i < samples; i++) {
    let u = (f32(i) + 0.5) / f32(samples);
    let v = radical_inverse(i);
    let phi = TAU * v;
    let cos_h = sqrt((1.0 - u) / (1.0 + (a2 - 1.0) * u));
    let sin_h = sqrt(max(0.0, 1.0 - cos_h * cos_h));
    let h = tangent * (sin_h * cos(phi)) + bitangent * (sin_h * sin(phi)) + n * cos_h;
    let l = normalize(2.0 * dot(n, h) * h - n);
    let nl = dot(n, l);
    if nl > 0.0 {
      acc += eval_studio(l, params.preset) * nl;
      wsum += nl;
    }
  }

  let col = acc / max(wsum, 1e-4);
  textureStore(out_env, vec2i(id.xy), i32(id.z), vec4f(col, 1.0));
}
