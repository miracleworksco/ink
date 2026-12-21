// Lightweight depth-tested 3D arrow overlay (mirrors viewport/src/viewer/arrows.wgsl).
// Drawn onto dispTex (rgba8unorm, sRGB-encoded) after display composite using a two-pass
// depth-prepass + equal-depth alpha-blend so overlapping arrows never double-blend, and
// occluded portions behind SDF geometry (gbuf) render faint (X-ray) for clear assembly guidance.

struct ArrowView {
  win: vec4f,     // xy: dispW, dispH; z: unused; w: near plane distance (mm)
  right: vec4f,   // xyz: camera right, w: aspect * lens_scale
  up: vec4f,      // xyz: camera up,    w: lens_scale
  fwd: vec4f,     // xyz: camera fwd,   w: unused
  seen: vec4f,    // xy: src jitter (px); zw: srcW, srcH
}

@group(0) @binding(0) var<uniform> view: ArrowView;
@group(0) @binding(1) var<storage, read> gbuf: array<u32>;

const UNFINISHED: u32 = 4u;
const SLACK: f32 = 1.002;
const FAINT: f32 = 0.28;

struct Out {
  @builtin(position) pos: vec4f,
  @location(0) rel: vec3f,
  @location(1) n: vec3f,
  @location(2) color: vec3f,
}

@vertex
fn vs(
  @location(0) m: vec4f,     // xy: ring unit circle, z: ring kind 0..5
  @location(1) tail: vec4f,  // xyz: tail - eye (mm), w: length (mm)
  @location(2) dir: vec4f,   // xyz: unit axis, w: shaft radius (mm)
  @location(3) side: vec4f,  // xyz: unit perp, w: head length (mm)
  @location(4) color: vec4f, // xyz: sRGB color, w: head radius (mm)
) -> Out {
  let len = tail.w;
  let base = max(0.0, len - side.w);
  let cone = normalize(vec3f(m.xy * max(side.w, 1e-4), max(color.w, 1e-4)));
  var z = 0.0;
  var rad = dir.w;
  var n = vec3f(m.xy, 0.0);
  switch u32(m.z) {
    case 0u: {}
    case 1u: { z = base; }
    case 2u: { n = vec3f(0.0, 0.0, -1.0); }
    case 3u: { z = base; rad = color.w; n = vec3f(0.0, 0.0, -1.0); }
    case 4u: { z = base; rad = color.w; n = cone; }
    default: { z = len; rad = 0.0; n = cone; }
  }
  let across = cross(dir.xyz, side.xyz);
  let v = tail.xyz + side.xyz * (m.x * rad) + across * (m.y * rad) + dir.xyz * z;
  var o: Out;
  // Reversed-Z depth: near / z_cam in [0, 1] -> greater-equal depth compare.
  o.pos = vec4f(
    dot(v, view.right.xyz) / view.right.w,
    dot(v, view.up.xyz) / view.up.w,
    view.win.w,
    dot(v, view.fwd.xyz),
  );
  if view.win.z > 0.0 {
    // Reversed depth with a constant homogeneous divisor.
    o.pos = vec4f(o.pos.xy, view.win.z * view.win.z / (max(0.0, o.pos.w) + view.win.z), view.win.z);
  }
  o.rel = v;
  o.n = side.xyz * n.x + across * n.y + dir.xyz * n.z;
  o.color = color.xyz;
  return o;
}

@fragment
fn fs(o: Out) -> @location(0) vec4f {
  let src_size = view.seen.zw;
  let near = vec2i(floor(o.pos.xy * src_size / view.win.xy - 0.5 - view.seen.xy + 0.5));
  let max_p = vec2i(max(i32(src_size.x) - 1, 0), max(i32(src_size.y) - 1, 0));
  let p = clamp(near, vec2i(0), max_p);
  let i = u32(p.y) * u32(src_size.x) + u32(p.x);
  var behind = false;
  if (gbuf[8u * i + 6u] & UNFINISHED) == 0u && bitcast<i32>(gbuf[8u * i + 4u]) >= 0 {
    behind = select(length(o.rel), dot(o.rel, view.fwd.xyz), view.win.z > 0.0) > bitcast<f32>(gbuf[8u * i]) * SLACK;
  }
  let d = select(normalize(o.rel), view.fwd.xyz, view.win.z > 0.0);
  let n = normalize(o.n);
  let l = normalize(-d + 0.35 * view.up.xyz - 0.25 * view.right.xyz);
  let lit = max(dot(n, l), 0.0);
  let shine = pow(max(dot(n, normalize(l - d)), 0.0), 40.0);
  let sky = 0.5 + 0.5 * n.z;
  let col = min(o.color * (0.30 + 0.62 * lit + 0.08 * sky) + vec3f(0.16 * shine), vec3f(1.0));
  let alpha = select(1.0, FAINT, behind);
  return vec4f(col * alpha, alpha);
}
