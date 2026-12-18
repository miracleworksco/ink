// Arrows over the picture (arrows.rs): each a shaft and a head, made from
// one mesh of rings (`m`: a ring's way round, x y, and which ring, z) by
// what each arrow is (its tail from the eye, its way and length, its
// shaft's and head's sizes), seen with the window's camera (show.wgsl's
// projection, its inverse). Where the picture's surface (what each pixel
// sees, lit/common.wgsl `G`: its depth first, the placed body fifth, the
// flags seventh) is nearer than the arrow, the arrow is drawn faint: a
// load on a far face still shows, and shows that it is behind. Drawn
// twice (arrows.rs): the nearest arrow's depth at each pixel, written
// nowhere else; then the colour where the depth is that one, so each pixel
// is laid over once, by the nearest arrow, in whatever order they came.
// (The same program both times, so the same depth: `@invariant`, which
// says so of different ones, is not in MSL before 2.1.)

struct View {
  win: vec4f,    // the window's width and height in pixels; z: 1 if it wants light, not colours for the eye; w: the near distance
  right: vec4f,  // w: the width over the height, times the lens's scale
  up: vec4f,     // w: the lens's scale
  fwd: vec4f,
  seen: vec4f,   // xy: the part of a pixel the picture's rays were moved by (show.wgsl `jit`)
}
struct Cam {
  eye: vec4f,
  right: vec4f,
  up: vec4f,
  fwd: vec4f,
  scale: f32,
  aspect: f32,
  width: u32,   // of the picture, which may be smaller than the window
  height: u32,
}
@group(0) @binding(0) var<uniform> view: View;
@group(0) @binding(1) var<uniform> cam: Cam;
@group(0) @binding(2) var<storage, read> seen: array<u32>;
const UNFINISHED: u32 = 4u; // lit/common.wgsl
// How much farther than the surface a point may be and still be in front
// of it (the picture's depth is its pixel's, not this point's).
const SLACK: f32 = 1.002;
const FAINT: f32 = 0.28;

struct Out {
  @builtin(position) pos: vec4f,
  @location(0) rel: vec3f,   // from the eye, mm
  @location(1) n: vec3f,
  @location(2) color: vec3f,
}

@vertex
fn vs(
  @location(0) m: vec4f,
  @location(1) tail: vec4f,  // from the eye; w: the length
  @location(2) dir: vec4f,   // unit; w: the shaft's radius
  @location(3) side: vec4f,  // unit, across the arrow; w: the head's length
  @location(4) color: vec4f, // w: the head's radius
) -> Out {
  let len = tail.w;
  let base = len - side.w;
  let cone = normalize(vec3f(m.xy * side.w, color.w));
  // Along the arrow, from the axis, and the way the surface faces.
  var z = 0.0;
  var rad = dir.w;
  var n = vec3f(m.xy, 0.0);
  switch u32(m.z) {
    case 0u: {}                                            // the shaft, at the tail
    case 1u: { z = base; }                                 // the shaft, under the head
    case 2u: { n = vec3f(0.0, 0.0, -1.0); }                // the tail's end
    case 3u: { z = base; rad = color.w; n = vec3f(0.0, 0.0, -1.0); } // the head's base
    case 4u: { z = base; rad = color.w; n = cone; }        // the head's side, at its base
    default: { z = len; rad = 0.0; n = cone; }             // the tip
  }
  let across = cross(dir.xyz, side.xyz);
  let v = tail.xyz + side.xyz * (m.x * rad) + across * (m.y * rad) + dir.xyz * z;
  var o: Out;
  // (Reversed depth: the near distance over how far in front.)
  o.pos = vec4f(dot(v, view.right.xyz) / view.right.w, dot(v, view.up.xyz) / view.up.w, view.win.w, dot(v, view.fwd.xyz));
  o.rel = v;
  o.n = side.xyz * n.x + across * n.y + dir.xyz * n.z;
  o.color = color.xyz;
  return o;
}

@fragment
fn fs(o: Out) -> @location(0) vec4f {
  // The picture's sample nearest this pixel's middle, as show.wgsl finds
  // it: each at its pixel's middle moved by the rays' jitter.
  let size = vec2f(f32(cam.width), f32(cam.height));
  let near = vec2i(round(o.pos.xy * size / view.win.xy - 0.5 - view.seen.xy));
  let p = clamp(near, vec2i(0), vec2i(i32(cam.width) - 1, i32(cam.height) - 1));
  let i = u32(p.y) * cam.width + u32(p.x);
  // (Nothing there, or not yet known: nothing in front.)
  var behind = false;
  if (seen[8u * i + 6u] & UNFINISHED) == 0u && bitcast<i32>(seen[8u * i + 4u]) >= 0 {
    behind = length(o.rel) > bitcast<f32>(seen[8u * i]) * SLACK;
  }
  // A lamp at the eye as shade.wgsl's, a little light from above.
  let d = normalize(o.rel);
  let n = normalize(o.n);
  let l = normalize(-d + 0.35 * view.up.xyz - 0.25 * view.right.xyz);
  let lit = max(dot(n, l), 0.0);
  let shine = pow(max(dot(n, normalize(l - d)), 0.0), 40.0);
  let sky = 0.5 + 0.5 * n.z;
  let col = min(o.color * (0.30 + 0.62 * lit + 0.08 * sky) + vec3f(0.16 * shine), vec3f(1.0));
  // (The colours are as the eye reads them; most windows want light.)
  let light = select(pow((col + 0.055) / 1.055, vec3f(2.4)), col / 12.92, col <= vec3f(0.04045));
  return vec4f(select(col, light, view.win.z > 0.5), select(1.0, FAINT, behind));
}
