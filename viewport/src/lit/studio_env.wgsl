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

// Overhead rectangular ceiling softbox projected onto z > 0 plane, with an
// optional directional scrim gradient (`gx`, `gy`) so even flat horizontal
// aluminum panels sweep smoothly from luminous highlight to rich midtone.
fn overhead_box(d: vec3f, cx: f32, cy: f32, hx: f32, hy: f32, feather: f32) -> f32 {
  if d.z <= 0.08 {
    return 0.0;
  }
  let p = d.xy / d.z;
  let wx = 1.0 - smoothstep(hx - feather, hx + feather, abs(p.x - cx));
  let wy = 1.0 - smoothstep(hy - feather, hy + feather, abs(p.y - cy));
  return wx * wy;
}

fn grad_overhead_box(d: vec3f, cx: f32, cy: f32, hx: f32, hy: f32, feather: f32, gx: f32, gy: f32) -> f32 {
  let w = overhead_box(d, cx, cy, hx, hy, feather);
  if w <= 0.0 {
    return 0.0;
  }
  let p = (d.xy / d.z - vec2f(cx, cy)) / vec2f(max(hx, 1e-3), max(hy, 1e-3));
  let ramp = clamp(1.0 + gx * p.x + gy * p.y, 0.35, 1.55);
  return w * ramp;
}

// Graduated vertical studio light card: smooth falloff from top-key edge to bottom
// so vertical sheet-metal walls and extrusions show natural photographic gradation.
fn grad_softbox(d: vec3f, center_az: f32, center_el: f32, half_az: f32, half_el: f32, feather: f32, gaz: f32, gel: f32) -> f32 {
  let az = atan2(d.y, d.x);
  let el = asin(clamp(d.z, -1.0, 1.0));
  var da = az - center_az;
  if da > PI { da -= TAU; }
  if da < -PI { da += TAU; }
  let de = el - center_el;
  let wx = 1.0 - smoothstep(half_az - feather, half_az + feather, abs(da));
  let wy = 1.0 - smoothstep(half_el - feather, half_el + feather, abs(de));
  let w = wx * wy;
  if w <= 0.0 {
    return 0.0;
  }
  let ramp = clamp(1.0 + gaz * (da / max(half_az, 1e-3)) + gel * (de / max(half_el, 1e-3)), 0.35, 1.55);
  return w * ramp;
}

// A crisp bright band just above the horizon all the way round (a cyclorama's
// lit sweep): the specular horizon line along every cylinder, fillet, and chamfer
// that reads unmistakably as machined metal.
fn horizon_line(d: vec3f) -> f32 {
  let el = asin(clamp(d.z, -1.0, 1.0));
  return 1.0 - smoothstep(0.012, 0.042, abs(el - 0.045));
}

// The floor's own bounce below the horizon: brightest where it meets the sweep,
// gently darker straight down while preserving form on undersides.
fn floor_bounce(d: vec3f) -> f32 {
  return 0.72 + 0.95 * exp(5.2 * min(d.z, 0.0));
}

fn eval_studio(d: vec3f, preset: u32) -> vec3f {
  // 0 = Lightbox (KeyShot/Apple-style luminous product cyclorama: wide graduated overhead scrim,
  //     warm key wall + cool fill card spanning below the horizon, focused negative-fill flags, crisp rim strips)
  // 1 = Dark Studio (sleek Leica/Apple dark sweep: high-contrast graduated key/overhead scrims,
  //     sculpted lower-horizon metallic cards, crisp dual cool rim strips for black hardware separation)
  // 2 = Workshop (warm neutral daylight softboxes + balanced bench bounce)
  if preset == 1u {
    // Dark Studio
    var c = mix(vec3f(0.036, 0.042, 0.056), vec3f(0.095, 0.112, 0.150), clamp(d.z * 0.5 + 0.5, 0.0, 1.0));
    if d.z < 0.0 {
      c = vec3f(0.038, 0.043, 0.055) * floor_bounce(d);
    }
    // Deep negative-fill studio flags between light strips for razor-sharp chrome & anodized banding
    let neg1 = softbox(d, -0.32, 0.06, 0.26, 0.30, 0.07);
    let neg2 = softbox(d, -2.92, 0.06, 0.26, 0.30, 0.07);
    let neg3 = softbox(d, 1.72, 0.08, 0.26, 0.28, 0.07);
    c *= 1.0 - 0.65 * max(neg1, max(neg2, neg3));
    // Subtle graduated ceiling wash: sweeps flat horizontal metal plates without flooding curved chrome/domes
    c += vec3f(0.55, 0.58, 0.64) * grad_overhead_box(d, -0.12, 0.32, 1.75, 1.35, 0.36, -0.50, -0.35);
    // Crisp high-contrast overhead studio light bar (sharp specular reflections on cylinders, chamfers, domes)
    c += vec3f(5.4, 5.35, 5.25) * overhead_box(d, -0.05, 0.15, 0.92, 0.28, 0.08);
    // Tall warm-white key strip spanning across horizon so front vertical metal walls have a silky gradient
    c += vec3f(4.4, 4.15, 3.80) * grad_softbox(d, -1.82, 0.16, 0.34, 0.48, 0.08, 0.25, 0.35);
    // Sculpted cool-silver fill card (front-right, deliberately softer than key for 3D face separation)
    c += vec3f(1.25, 1.36, 1.56) * grad_softbox(d, 0.60, -0.16, 0.36, 0.30, 0.10, -0.22, 0.28);
    // Secondary back-left subtle bounce card for 360-degree orbit continuity
    c += vec3f(0.95, 1.04, 1.20) * grad_softbox(d, 2.38, -0.16, 0.36, 0.28, 0.10, 0.20, 0.25);
    // Crisp dual cool rim strips (back-right & back-left) so black belts, heatsinks & screws pop cleanly
    c += vec3f(4.6, 5.3, 6.4) * softbox(d, 0.98, 0.34, 0.12, 0.46, 0.04);
    c += vec3f(3.2, 3.7, 4.5) * softbox(d, 2.48, 0.32, 0.12, 0.44, 0.04);
    c += vec3f(0.68, 0.76, 0.92) * horizon_line(d);
    return c;
  }

  if preset == 2u {
    // Neutral Workshop
    var c: vec3f;
    if d.z < 0.0 {
      c = vec3f(0.38, 0.36, 0.33) * floor_bounce(d);
    } else {
      let h = pow(1.0 - d.z, 2.6);
      c = mix(vec3f(0.42, 0.43, 0.46), vec3f(0.78, 0.73, 0.66), h);
    }
    // Focused negative-fill contrast flags
    let neg1 = softbox(d, -0.35, 0.10, 0.26, 0.28, 0.08);
    let neg2 = softbox(d, 1.68, 0.10, 0.26, 0.28, 0.08);
    c *= 1.0 - 0.58 * max(neg1, neg2);
    // Subtle graduated warm ceiling wash + crisp overhead skylight panel
    c += vec3f(0.75, 0.72, 0.66) * grad_overhead_box(d, -0.12, 0.28, 1.75, 1.35, 0.36, -0.45, -0.30);
    c += vec3f(4.2, 4.02, 3.76) * overhead_box(d, -0.08, 0.10, 0.98, 0.44, 0.14);
    // Tall warm side window key spanning across the horizon
    c += vec3f(3.7, 3.48, 3.16) * grad_softbox(d, -1.80, 0.16, 0.40, 0.48, 0.10, 0.25, 0.32);
    // Lower-horizon bounce fill card (front-right)
    c += vec3f(1.35, 1.34, 1.32) * grad_softbox(d, 0.62, -0.18, 0.44, 0.34, 0.12, -0.22, 0.28);
    // Cool opposite rim/fill strip
    c += vec3f(2.4, 2.55, 2.90) * softbox(d, 1.08, 0.36, 0.18, 0.42, 0.07);
    c += vec3f(1.15, 1.10, 1.00) * horizon_line(d);
    return c;
  }

  // Preset 0: Lightbox (Apple/KeyShot-style industrial product cyclorama)
  var c: vec3f;
  if d.z < 0.0 {
    // Balanced luminous sweep bounce so vertical aluminum reads crisp silver with real tonal depth
    c = vec3f(0.35, 0.37, 0.40) * floor_bounce(d);
  } else {
    let h = pow(1.0 - d.z, 2.6);
    c = mix(vec3f(0.34, 0.37, 0.43), vec3f(0.76, 0.78, 0.82), h);
  }
  // Crisp negative-fill studio flags placed between light cards so curved & chamfered metals
  // display unmistakable dark-to-bright machined banding without blacking out flat vertical walls.
  let neg1 = softbox(d, -0.32, 0.06, 0.27, 0.31, 0.07);
  let neg2 = softbox(d, -2.92, 0.06, 0.27, 0.31, 0.07);
  let neg3 = softbox(d, 1.72, 0.06, 0.25, 0.29, 0.07);
  c *= 1.0 - 0.72 * max(neg1, max(neg2, neg3));
  // Subtle graduated overhead scrim: sweeps flat aluminum covers smoothly without washing out chrome/domes
  c += vec3f(0.85, 0.88, 0.92) * grad_overhead_box(d, -0.12, 0.32, 1.80, 1.40, 0.36, -0.55, -0.38);
  // Crisp main overhead softbox core (razor-clean studio reflection on domes, bends, fasteners, cylinders)
  c += vec3f(5.0, 5.05, 5.15) * overhead_box(d, -0.05, 0.08, 0.95, 0.34, 0.09);
  // Tall front-left warm key light wall spanning across the horizon
  c += vec3f(3.85, 3.74, 3.58) * grad_softbox(d, -1.82, 0.14, 0.38, 0.48, 0.09, 0.25, 0.35);
  // Front-right sculpted cool fill card (deliberately lower than key so adjacent faces separate cleanly)
  c += vec3f(1.15, 1.22, 1.32) * grad_softbox(d, 0.62, -0.18, 0.40, 0.32, 0.11, -0.22, 0.28);
  // Back-left lower-horizon bounce card (keeps vertical faces luminous from rear/left orbits)
  c += vec3f(1.05, 1.11, 1.20) * grad_softbox(d, 2.38, -0.18, 0.38, 0.30, 0.11, 0.20, 0.25);
  // Crisp cool rim strips on opposite back corners for sharp silver edge definition
  c += vec3f(4.0, 4.45, 5.20) * softbox(d, 1.00, 0.36, 0.13, 0.44, 0.045);
  c += vec3f(2.8, 3.15, 3.85) * softbox(d, 2.52, 0.34, 0.13, 0.40, 0.045);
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
