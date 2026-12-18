// 4x MSAA depth-tested 3D polyline / streamline / witness-caliper capsule shader.
// Mirrors arrows.wgsl: reversed-Z depth prepass + equal-depth premultiplied alpha render
// into a 4x MSAA target resolved and composited over the frame, solid in front of geometry
// and subtle X-ray behind occluding walls.

struct PolyView {
  win: vec4f,    // xy: width, height; z: wants_light; w: near plane (mm)
  right: vec4f,  // xyz: camera right; w: aspect * scale
  up: vec4f,     // xyz: camera up; w: scale
  fwd: vec4f,    // xyz: camera fwd; w: time_s
  seen: vec4f,   // xy: src jitter (px); zw: unused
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

@group(0) @binding(0) var<uniform> view: PolyView;
@group(0) @binding(1) var<uniform> cam: Cam;
@group(0) @binding(2) var<storage, read> seen: array<u32>;
@group(0) @binding(3) var<uniform> lit: Lit;
@group(0) @binding(4) var<storage, read> veil: array<u32>;

const UNFINISHED: u32 = 4u;
const VEIL_EXIT: i32 = 1 << 29;
const SLACK: f32 = 1.002;
const FAINT: f32 = 0.44;

struct Out {
  @builtin(position) pos: vec4f,
  @location(0) rel: vec3f,
  @location(1) n: vec3f,
  @location(2) color: vec3f,
  @location(3) uv: vec4f, // x: arc-length mm along polyline, y: flags (bit0 directed, bit1 animated), z: t_seg 0..1, w: radius
}

@vertex
fn vs(
  @location(0) m: vec4f,       // xy: ring unit circle, z: end (0=start, 1=end), w: unused
  @location(1) p0: vec4f,      // xyz: start - eye (mm), w: radius_mm
  @location(2) p1: vec4f,      // xyz: end - eye (mm), w: s0 arc-length mm
  @location(3) c0: vec4f,      // xyz: start sRGB color, w: s1 arc-length mm
  @location(4) c1: vec4f,      // xyz: end sRGB color, w: flags (0=plain, 1=directed, 2=animated, 3=both)
) -> Out {
  let seg = p1.xyz - p0.xyz;
  let seg_len = length(seg);
  let dir = select(vec3f(0.0, 0.0, 1.0), seg / seg_len, seg_len > 1e-6);
  let ref_ax = select(vec3f(0.0, 0.0, 1.0), vec3f(1.0, 0.0, 0.0), abs(dir.z) > 0.9);
  let side = normalize(cross(dir, ref_ax));
  // Right-handed basis `(side, across, dir)` so CCW ring quads always face outward for back-face culling.
  let across = cross(dir, side);
  let rad = max(p0.w, 1e-3);
  let t_end = clamp(m.z, 0.0, 1.0);
  // Slight axial end-overlap seals cylinder joints smoothly around tight 90-degree bends.
  let overlap = min(rad * 0.22, seg_len * 0.18);
  let center = mix(p0.xyz, p1.xyz, t_end) + dir * ((t_end * 2.0 - 1.0) * overlap);
  let v = center + (side * m.x + across * m.y) * rad;

  var o: Out;
  o.pos = vec4f(dot(v, view.right.xyz) / view.right.w, dot(v, view.up.xyz) / view.up.w, view.win.w, dot(v, view.fwd.xyz));
  o.rel = v;
  o.n = normalize(side * m.x + across * m.y);
  o.color = mix(c0.xyz, c1.xyz, t_end);
  o.uv = vec4f(mix(p1.w, c0.w, t_end), c1.w, t_end, rad);
  return o;
}

@fragment
fn fs(o: Out) -> @location(0) vec4f {
  let n_raw = normalize(o.n);
  let has_slice = any(lit.slice.xyz != vec3f(0.0));
  if has_slice {
    let center_rel = o.rel - n_raw * o.uv.w;
    let h_center = dot(center_rel, lit.slice.xyz) + lit.slice.w;
    // In sliced mode, keep streamlines in a crisp shallow slab beside the cut plane so deep-wall
    // streamlines never contradict the midplane colormap while midplane ribbons stay 100% intact.
    let front_tol = max(o.uv.w * 2.5, 0.28);
    let back_slab = max(o.uv.w * 11.0, 1.15);
    if h_center < -front_tol || h_center > back_slab {
      discard;
    }
  }

  let size = vec2f(f32(cam.width), f32(cam.height));
  let near = vec2i(round(o.pos.xy * size / view.win.xy - 0.5 - view.seen.xy));
  let p = clamp(near, vec2i(0), vec2i(i32(cam.width) - 1, i32(cam.height) - 1));
  let i = u32(p.y) * cam.width + u32(p.x);

  let g_flags = seen[8u * i + 6u];
  let g_finished = (g_flags & UNFINISHED) == 0u;
  let g_valid = g_finished && bitcast<i32>(seen[8u * i + 4u]) >= 0;
  let g_t = select(1e30, bitcast<f32>(seen[8u * i]), g_valid);
  let v_inst = select(-1, bitcast<i32>(veil[8u * i + 7u]), g_finished && (g_flags & 1u) != 0u);
  let v_valid = v_inst >= 0;
  let v_exit = v_valid && (v_inst & VEIL_EXIT) != 0;
  let v_t = select(1e30, bitcast<f32>(veil[8u * i + 3u]), v_valid);
  var behind = false;
  if g_valid {
    behind = length(o.rel) > g_t * SLACK;
  }

  // In sliced mode, strictly clip streamlines against solid or ghosted cut-caps and outer void:
  // a streamline can never draw over solid/ghosted cut faces or poke past a pipe corner into air.
  if has_slice {
    if v_exit {
      discard;
    }
    if g_valid {
      if behind {
        discard;
      }
      let d_ray = normalize(o.rel);
      let dn_s = dot(d_ray, lit.slice.xyz);
      if lit.slice.w < 0.0 && dn_s > 1e-5 {
        let t_slice_ray = -lit.slice.w / dn_s;
        if g_t <= t_slice_ray + max(0.08, t_slice_ray * 3.0e-3) {
          var gn = vec3f(
            bitcast<f32>(seen[8u * i + 1u]),
            bitcast<f32>(seen[8u * i + 2u]),
            bitcast<f32>(seen[8u * i + 3u]),
          );
          let gnl = length(gn);
          if gnl > 1e-6 {
            gn = gn / gnl;
            gn = select(gn, -gn, dot(gn, d_ray) > 0.0);
            if dot(gn, -lit.slice.xyz) > 0.85 {
              discard;
            }
          }
        }
      }
    } else if !v_valid || length(o.rel) > v_t * SLACK {
      discard;
    }
  }

  let d = normalize(o.rel);
  let n = select(n_raw, -n_raw, dot(n_raw, d) > 0.0);
  let l = normalize(-d + 0.35 * view.up.xyz - 0.25 * view.right.xyz);
  let diffuse = max(dot(n, l), 0.0);
  let shine = pow(max(dot(n, normalize(l - d)), 0.0), 48.0);
  let sky = 0.5 + 0.5 * n.z;
  // Crisp cylindrical rim darkening keeps bright streamlines legible even over matching cut-plane colors.
  let ndotv = max(dot(n, -d), 0.0);
  let rim = mix(0.46, 1.0, pow(ndotv, 0.38));
  var base = o.color;

  let flags = u32(round(o.uv.y));
  if (flags & 2u) != 0u {
    let pitch = max(o.uv.w * 36.0, 4.4);
    let base_lum = dot(base, vec3f(0.2126, 0.7152, 0.0722));
    let lift_scale = mix(0.22, 0.45, smoothstep(0.08, 0.45, base_lum));
    let phase = fract(o.uv.x / pitch - view.fwd.w * 1.25);
    let tail = smoothstep(0.45, 0.90, phase) * (1.0 - smoothstep(0.90, 0.955, phase));
    base = min(base * (1.0 + lift_scale * tail), vec3f(1.0));
  }

  let col = min(base * (0.30 + 0.60 * diffuse + 0.10 * sky) * rim + vec3f(0.18 * shine), vec3f(1.0));
  let light = select(pow((col + 0.055) / 1.055, vec3f(2.4)), col / 12.92, col <= vec3f(0.04045));
  let out_rgb = select(col, light, view.win.z > 0.5);
  let alpha = select(1.0, FAINT, behind);
  return vec4f(out_rgb * alpha, alpha);
}
