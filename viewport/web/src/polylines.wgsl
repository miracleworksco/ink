// WebGPU 4x MSAA depth-tested 3D polyline / streamline / witness-caliper capsule shader.
// Mirrors viewport/src/viewer/polylines.wgsl, outputting premultiplied sRGB for 4x MSAA resolve.

struct PolyView {
  win: vec4f,    // xy: dispW, dispH; z: unused; w: near plane (mm)
  right: vec4f,  // xyz: camera right; w: aspect * scale
  up: vec4f,     // xyz: camera up; w: scale
  fwd: vec4f,    // xyz: camera fwd; w: time_s
  seen: vec4f,   // xy: src jitter (px); zw: srcW, srcH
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
@group(0) @binding(1) var<storage, read> gbuf: array<u32>;
@group(0) @binding(2) var<uniform> lit: Lit;
@group(0) @binding(3) var<storage, read> veil: array<u32>;

const UNFINISHED: u32 = 4u;
const VEIL_EXIT: i32 = 1 << 29;
const SLACK: f32 = 1.002;
const FAINT: f32 = 0.44;

struct Out {
  @builtin(position) pos: vec4f,
  @location(0) rel: vec3f,
  @location(1) n: vec3f,
  @location(2) color: vec3f,
  @location(3) uv: vec4f,
}

@vertex
fn vs(
  @location(0) m: vec4f,
  @location(1) p0: vec4f,
  @location(2) p1: vec4f,
  @location(3) c0: vec4f,
  @location(4) c1: vec4f,
) -> Out {
  let seg = p1.xyz - p0.xyz;
  let seg_len = length(seg);
  let dir = select(vec3f(0.0, 0.0, 1.0), seg / seg_len, seg_len > 1e-6);
  let ref_ax = select(vec3f(0.0, 0.0, 1.0), vec3f(1.0, 0.0, 0.0), abs(dir.z) > 0.9);
  let side = normalize(cross(dir, ref_ax));
  let across = cross(dir, side);
  let rad = max(p0.w, 1e-3);
  let t_end = clamp(m.z, 0.0, 1.0);
  let overlap = min(rad * 0.22, seg_len * 0.18);
  let center = mix(p0.xyz, p1.xyz, t_end) + dir * ((t_end * 2.0 - 1.0) * overlap);
  let v = center + (side * m.x + across * m.y) * rad;

  var o: Out;
  o.pos = vec4f(dot(v, view.right.xyz) / view.right.w, dot(v, view.up.xyz) / view.up.w, view.win.w, dot(v, view.fwd.xyz));
  if view.win.z > 0.0 {
    // Reversed depth with a constant homogeneous divisor.
    o.pos = vec4f(o.pos.xy, view.win.z * view.win.z / (max(0.0, o.pos.w) + view.win.z), view.win.z);
  }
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
    let front_tol = max(o.uv.w * 2.5, 0.28);
    let back_slab = max(o.uv.w * 11.0, 1.15);
    if h_center < -front_tol || h_center > back_slab {
      discard;
    }
  }

  let src_size = view.seen.zw;
  let near = vec2i(floor(o.pos.xy * src_size / view.win.xy - 0.5 - view.seen.xy + 0.5));
  let max_p = vec2i(max(i32(src_size.x) - 1, 0), max(i32(src_size.y) - 1, 0));
  let p = clamp(near, vec2i(0), max_p);
  let i = u32(p.y) * u32(src_size.x) + u32(p.x);

  let g_flags = gbuf[8u * i + 6u];
  let g_finished = (g_flags & UNFINISHED) == 0u;
  let g_valid = g_finished && bitcast<i32>(gbuf[8u * i + 4u]) >= 0;
  let g_t = select(1e30, bitcast<f32>(gbuf[8u * i]), g_valid);
  let v_inst = select(-1, bitcast<i32>(veil[8u * i + 7u]), g_finished && (g_flags & 1u) != 0u);
  let v_valid = v_inst >= 0;
  let v_exit = v_valid && (v_inst & VEIL_EXIT) != 0;
  let v_t = select(1e30, bitcast<f32>(veil[8u * i + 3u]), v_valid);
  var behind = false;
  if g_valid {
    behind = select(length(o.rel), dot(o.rel, view.fwd.xyz), view.win.z > 0.0) > g_t * SLACK;
  }
  if has_slice {
    if v_exit {
      discard;
    }
    if g_valid {
      if behind {
        discard;
      }
      let d_ray = select(normalize(o.rel), view.fwd.xyz, view.win.z > 0.0);
      let dn_s = dot(d_ray, lit.slice.xyz);
      if lit.slice.w < 0.0 && dn_s > 1e-5 {
        let t_slice_ray = -lit.slice.w / dn_s;
        if g_t <= t_slice_ray + max(0.08, t_slice_ray * 3.0e-3) {
          var gn = vec3f(
            bitcast<f32>(gbuf[8u * i + 1u]),
            bitcast<f32>(gbuf[8u * i + 2u]),
            bitcast<f32>(gbuf[8u * i + 3u]),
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
    } else if !v_valid || select(length(o.rel), dot(o.rel, view.fwd.xyz), view.win.z > 0.0) > v_t * SLACK {
      discard;
    }
  }

  let d = select(normalize(o.rel), view.fwd.xyz, view.win.z > 0.0);
  let n = select(n_raw, -n_raw, dot(n_raw, d) > 0.0);
  let l = normalize(-d + 0.35 * view.up.xyz - 0.25 * view.right.xyz);
  let diffuse = max(dot(n, l), 0.0);
  let shine = pow(max(dot(n, normalize(l - d)), 0.0), 48.0);
  let sky = 0.5 + 0.5 * n.z;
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
  let alpha = select(1.0, FAINT, behind);
  return vec4f(col * alpha, alpha);
}
