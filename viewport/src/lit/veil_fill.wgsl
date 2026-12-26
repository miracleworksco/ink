// A moving picture's clear walls and ghosts, traced for one pixel in each block of 2 x 2 or 4 x 4 of the picture (sheets.wgsl
// `sheets_tiled`, `round.spare.x`), and here given to the rest. They are nearly all of what a picture of ghosts costs, and a
// faint film: so the solid parts among them, which the eye follows, can be drawn at several times as many pixels.
//
// A pixel takes the traced ones around it by how near each is, and by whether what is solid behind each is what is solid
// behind it: a ghost behind a part shows beside it and not over it, up to the part's own edge. Which pixel of a block is
// traced changes from picture to picture, for the window's history to gather (viewer/show.wgsl).
struct G {
  t: f32,
  nx: f32,
  ny: f32,
  nz: f32,
  inst: i32,
  look: u32,
  flags: u32,  // 1: the ray crossed a clear or ghosted body's bounds, and its veil is to be read
  sun: u32,
}
struct Veil {
  glare: vec3f,
  front_t: f32,
  tint: vec3f,
  front_inst: i32,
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
struct Round {
  y0: u32,
  rows: u32,
  listed: u32,
  first: u32,
  more: vec4u,
  pool: u32,
  shares: u32,
  spare: vec2u,
}
@group(0) @binding(0) var<uniform> cam: Cam;
@group(0) @binding(21) var<storage, read> gbuf: array<G>;
@group(0) @binding(25) var<storage, read_write> veil: array<Veil>;
@group(0) @binding(40) var<uniform> round: Round;
@group(0) @binding(42) var<storage, read_write> left: array<atomic<u32>>;
@group(0) @binding(54) var<storage, read_write> fargs: array<u32>;
const LEFT_AT: u32 = 80u; // common.wgsl
const UNFINISHED: u32 = 4u;

// As plan_sheets.wgsl `plan_tiles`, a group for as many tiles as have 64 blocks.
@compute @workgroup_size(1)
fn plan_coarse() {
  let tiles = 2u * ((round.spare.x >> 1u) & 3u);
  let n = (atomicLoad(&left[9]) + (1u << tiles) - 1u) >> tiles;
  fargs[16] = min(n, 65535u);
  fargs[17] = (n + 65534u) / 65535u;
  fargs[18] = 1u;
}

// Every tile's group, for `gather` and `fill`.
@compute @workgroup_size(1)
fn plan_fill() {
  let n = atomicLoad(&left[9]);
  fargs[16] = min(n, 65535u);
  fargs[17] = (n + 65534u) / 65535u;
  fargs[18] = 1u;
}

// The tile of group `wg`, in pixels. None: x is past the picture.
fn tile_of(wg: vec3u) -> vec2u {
  let n = wg.x + 65535u * wg.y;
  if n >= atomicLoad(&left[9]) || LEFT_AT + cam.width * cam.height + n >= arrayLength(&left) {
    return vec2u(0xffffffu, 0u);
  }
  let tile = atomicLoad(&left[arrayLength(&left) - 1u - n]);
  return vec2u((tile & 0xffffu) * 8u, round.y0 + (tile >> 16u) * 8u);
}

fn log_side() -> u32 {
  return (round.spare.x >> 1u) & 3u;
}
fn traced_at() -> vec2u {
  return vec2u((round.spare.x >> 3u) & 3u, (round.spare.x >> 5u) & 3u);
}
// Where block `b`'s is put by, past the picture's own veil: a moving picture has fewer pixels than there is room for.
fn put_by(b: vec2u) -> u32 {
  return cam.width * cam.height + b.y * ((cam.width >> log_side()) + 1u) + b.x;
}

// The traced ones put by, for `fill` to read while it writes over them.
@compute @workgroup_size(4, 4)
fn gather(@builtin(local_invocation_id) at: vec3u, @builtin(workgroup_id) wg: vec3u) {
  let side = 8u >> log_side();
  let px = tile_of(wg) + (at.xy << vec2u(log_side())) + traced_at();
  if any(at.xy >= vec2u(side)) || px.x >= cam.width || px.y >= cam.height {
    return;
  }
  let i = px.y * cam.width + px.x;
  if (gbuf[i].flags & 1u) != 0u {
    veil[put_by(px >> vec2u(log_side()))] = veil[i];
  }
}

struct Sum {
  glare: vec3f,
  tint: vec3f,
  w: f32,
  front_t: f32,
  front_inst: i32,
  front_w: f32,
}

// Whether what is solid behind two pixels is one surface: the same body, or as far.
fn alike(a: G, b: G) -> bool {
  if a.inst < 0 || b.inst < 0 {
    return a.inst < 0 && b.inst < 0;
  }
  return a.inst == b.inst || abs(a.t - b.t) < 0.02 * a.t;
}

fn take(s: ptr<function, Sum>, me: G, block: vec2i, near: f32, only_alike: bool) {
  let q = vec2i(vec2u(max(block, vec2i(0))) << vec2u(log_side())) + vec2i(traced_at());
  if any(block < vec2i(0)) || q.x >= i32(cam.width) || q.y >= i32(cam.height) {
    return;
  }
  let g = gbuf[u32(q.y) * cam.width + u32(q.x)];
  if (g.flags & UNFINISHED) != 0u || (only_alike && !alike(me, g)) {
    return;
  }
  (*s).w += near;
  // (None in front of it: nothing sent, and all let through.)
  var v = Veil(vec3f(0.0), 1e30, vec3f(1.0), -1);
  if (g.flags & 1u) != 0u {
    v = veil[put_by(vec2u(block))];
  }
  (*s).glare += near * v.glare;
  (*s).tint += near * v.tint;
  if near > (*s).front_w {
    (*s).front_t = v.front_t;
    (*s).front_inst = v.front_inst;
    (*s).front_w = near;
  }
}

@compute @workgroup_size(8, 8)
fn fill(@builtin(local_invocation_id) at: vec3u, @builtin(workgroup_id) wg: vec3u) {
  let px = tile_of(wg) + at.xy;
  if px.x >= cam.width || px.y >= cam.height {
    return;
  }
  let i = px.y * cam.width + px.x;
  let me = gbuf[i];
  if (me.flags & 1u) == 0u || (me.flags & UNFINISHED) != 0u {
    return;
  }
  // The nine blocks about it, by a quadratic B-spline: the traced pixels themselves too, or they would stand out as dots.
  let u = (vec2f(px) - vec2f(traced_at())) / f32(1u << log_side());
  let mid = floor(u + 0.5);
  let d = u - mid;
  let wx = array<vec2f, 3>(0.5 * (0.5 - d) * (0.5 - d), 0.75 - d * d, 0.5 * (0.5 + d) * (0.5 + d));
  var s = Sum(vec3f(0.0), vec3f(0.0), 0.0, 1e30, -1, 0.0);
  for (var c = 0; c < 9; c++) {
    let o = vec2i(c % 3, c / 3);
    take(&s, me, vec2i(mid) + o - 1, wx[o.x].x * wx[o.y].y, true);
  }
  if s.w < 1e-3 {
    // (A part, or a gap, that no traced pixel saw: whatever is behind them.)
    for (var c = 0; c < 9; c++) {
      let o = vec2i(c % 3, c / 3);
      take(&s, me, vec2i(mid) + o - 1, wx[o.x].x * wx[o.y].y + 1e-4, false);
    }
  }
  // (Beside a ghost a pixel has some of its film, and nothing in front: what is there is not the ghost's to be picked by.)
  if s.w <= 0.0 {
    veil[i] = Veil(vec3f(0.0), 1e30, vec3f(1.0), -1);
    return;
  }
  veil[i] = Veil(s.glare / s.w, s.front_t, s.tint / s.w, s.front_inst);
}
