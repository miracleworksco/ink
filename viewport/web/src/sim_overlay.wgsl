// WebGPU screen-space simulation witness reticle pass (drawn onto dispTex after
// display composite and before blit; scalar fields run per-sample in sim_scalar.wgsl
// so resting multi-sample AA and moving TAA preserve crisp, fringe-free silhouettes).

struct OverlayUniform {
  win: vec4f,  // xy: dispW, dispH; z: unused; w: studio_dark (0 light, 1 dark)
  seen: vec4f, // xy: src jitter (px); zw: unused
  info: vec4u, // x: witness_count; yzw: unused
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

struct WitnessGpu {
  a: vec4f,
  b: vec4f,
  color: vec4f,
  info: vec4u,
}

@group(0) @binding(0) var<uniform> ov: OverlayUniform;
@group(0) @binding(1) var<uniform> cam: Cam;
@group(0) @binding(2) var<storage, read> seen: array<u32>;
@group(0) @binding(3) var<storage, read> witnesses: array<WitnessGpu>;

const PI: f32 = 3.14159265;
const UNFINISHED: u32 = 4u;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
  return vec4f(f32((i << 1u) & 2u) * 2.0 - 1.0, f32(i & 2u) * 2.0 - 1.0, 0.0, 1.0);
}

fn project_world(pt: vec3f) -> vec3f {
  let rel = pt - cam.eye.xyz;
  let z = select(dot(rel, cam.fwd.xyz), cam.eye.w, cam.eye.w > 0.0);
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
  let q = clamp(
    vec2i(floor(proj.xy * size / ov.win.xy - 0.5 - ov.seen.xy + 0.5)),
    vec2i(0),
    vec2i(max(i32(cam.width) - 1, 0), max(i32(cam.height) - 1, 0)),
  );
  let idx = u32(q.y) * cam.width + u32(q.x);
  if (seen[8u * idx + 6u] & UNFINISHED) != 0u || bitcast<i32>(seen[8u * idx + 4u]) < 0 {
    return false;
  }
  let g_t = bitcast<f32>(seen[8u * idx]);
  let pt_dist = select(length(world_pt - cam.eye.xyz), dot(world_pt - cam.eye.xyz, cross(cam.up.xyz, cam.right.xyz)), cam.eye.w > 0.0);
  return pt_dist > g_t * 1.018;
}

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
  var out_rgb = vec3f(0.0);
  var out_a = 0.0;

  let w_count = min(ov.info.x, arrayLength(&witnesses));
  if w_count > 0u {
    let default_outline = select(vec3f(0.07, 0.08, 0.10), vec3f(0.96, 0.97, 0.99), ov.win.w > 0.5);
    for (var k = 0u; k < w_count; k++) {
      let w = witnesses[k];
      let c_mm = select(w.a.xyz, 0.5 * (w.a.xyz + w.b.xyz), w.b.w > 0.5);
      let proj = project_world(c_mm);
      if proj.z <= 0.0 {
        continue;
      }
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

  return vec4f(out_rgb, out_a);
}
