// A moving picture's pass before the eye's (and, in the web player, a big
// model's first resting sample's): for each pixel, the body the picture before
// showed where this pixel's ray now looks, for the eye to walk first (eye.wgsl
// `walk_first`), and the blocker its lamp ray met (lamp.wgsl). Only a guess:
// the eye's walk tests it and every body that could be nearer as it does any,
// so a wrong one costs a little time and nothing else. Most are right (the same body nine pixels of
// ten on a turning model), and a ray that has its hit before it walks the
// tree stops in each body in front at that hit, not at the body's far side.
//
// Where the ray's surface is, to find it in the picture before: first at the
// depth the picture before had at this screen position (else about how far the
// model is), then refined at the surface the picture before had there, thrice.

struct Cam {
  eye: vec4f,    // `before`: its eye from this picture's, w: fallback distance to model centre.
  right: vec4f,
  up: vec4f,
  fwd: vec4f,    // `before`, w: the floor's height from this picture's eye (1e30: no floor).
  scale: f32,
  aspect: f32,
  width: u32,
  height: u32,
}
const UNFINISHED: u32 = 4u;
const NONE: u32 = 0xffffffffu;

@group(0) @binding(0) var<uniform> cam: Cam;
@group(0) @binding(1) var<uniform> before: Cam;
// What each pixel of the picture before saw (the eye's pass has yet to write this one's):
// its G (common.wgsl, 32 bytes) as two 16-byte rows, gbuf[2i] = (t, nx, ny, nz) and
// gbuf[2i + 1] = (inst, look, flags, sun). The second alone tells sky, floor and the
// unfinished; only a body's pixel reads its depth from the first.
@group(0) @binding(2) var<storage, read> gbuf: array<vec4u>;
@group(0) @binding(3) var seeds: texture_storage_2d<r32uint, write>;

//W: // Moving web frames with fewer than 65535 instances can reuse the display hit
//W: // (shade.wgsl src_meta) instead of reading 32 bytes per pixel. Its high half is
//W: // the blocker + 1, or 65535 to use the original hit (glass or unfinished).
//W: @group(0) @binding(4) var<storage, read> image: array<u32>;
//W: fn packed_hit(i: u32) -> u32 {
//W:   if before.right.w > 0.0 {
//W:     return image[u32(before.right.w) + 2u * i + 1u];
//W:   }
//W:   return NONE;
//W: }

// A pixel of the picture before: its instance, flags and lamp's answer (`gbuf[2i + 1]`).
struct Seen {
  inst: i32,
  flags: u32,
  sun: u32,
}
fn seen_at(i: u32) -> Seen {
//W:   let key = packed_hit(i);
//W:   if (key >> 16u) != 65535u {
//W:     return Seen(i32(key & 65535u) - 1, 0u, key & 0xffff0000u);
//W:   }
  let b = gbuf[2u * i + 1u];
  return Seen(bitcast<i32>(b.x), b.z, b.w);
}
// Its depth (`gbuf[2i].x`), read only where it shows a body.
fn depth_at(i: u32) -> f32 {
//W:   if (packed_hit(i) >> 16u) != 65535u {
//W:     return bitcast<f32>(image[u32(before.right.w) + 2u * i]);
//W:   }
  return bitcast<f32>(gbuf[2u * i].x);
}

fn facing(c: Cam) -> vec3f {
  let f = cross(c.up.xyz, c.right.xyz);
  return normalize(select(-f, f, dot(f, c.fwd.xyz) > 0.0));
}
fn dir_of(c: Cam, p: vec2u) -> vec3f {
  let px = (2.0 * (f32(p.x) + 0.5) / f32(c.width) - 1.0) * c.aspect * c.scale;
  let py = (1.0 - 2.0 * (f32(p.y) + 0.5) / f32(c.height)) * c.scale;
  return normalize(c.fwd.xyz + c.right.xyz * px + c.up.xyz * py);
}
// What `pixel_at` reads of a camera that is the same for every point: its
// facing, and its forward's share along that, its right and its up.
struct Facing {
  f0: vec3f,
  fz: f32,
  fx: f32,
  fy: f32,
}
fn facing_of(c: Cam) -> Facing {
  let f0 = facing(c);
  return Facing(f0, dot(c.fwd.xyz, f0), dot(c.fwd.xyz, c.right.xyz), dot(c.fwd.xyz, c.up.xyz));
}
// The pixel of `c` (facing `cf`) whose ray passes the point `q` from its eye (x below zero: none).
fn pixel_at(c: Cam, cf: Facing, q: vec3f) -> vec2i {
  let z = dot(q, cf.f0);
  if !(z > 0.0) {
    return vec2i(-1);
  }
  let s = z / cf.fz;
  let px = dot(q, c.right.xyz) / s - cf.fx;
  let py = dot(q, c.up.xyz) / s - cf.fy;
  let at = vec2f((px / (c.aspect * c.scale) + 1.0) * 0.5 * f32(c.width), (1.0 - py / c.scale) * 0.5 * f32(c.height));
  if !(at.x >= 0.0 && at.y >= 0.0 && at.x < f32(c.width) && at.y < f32(c.height)) {
    return vec2i(-1);
  }
  return vec2i(at);
}

@compute @workgroup_size(8, 8)
fn seed(@builtin(global_invocation_id) id: vec3u) {
  if id.x >= cam.width || id.y >= cam.height {
    return;
  }
  var out = NONE;
  var blocker = 0u;
  let d = dir_of(cam, id.xy);
  var t = before.eye.w;
  // Seed initial depth guess from the same screen UV in the picture before
  // (already within ~1% of the true surface depth on a 60 FPS orbit, even on wide 10x scenes).
  let q0 = vec2u(
    min((id.x * before.width) / max(cam.width, 1u), before.width - 1u),
    min((id.y * before.height) / max(cam.height, 1u), before.height - 1u),
  );
  let i0 = q0.y * before.width + q0.x;
  let g0 = seen_at(i0);
  let bf = facing_of(before);
  // (The blockers are packed only where `cam.right.w == 1.0`: else none is looked for.)
  let blockers = cam.right.w == 1.0;
  if (g0.flags & UNFINISHED) == 0u {
    if g0.inst >= 0 {
      let t0 = dot(before.eye.xyz + dir_of(before, q0) * depth_at(i0), d);
      if t0 > 0.0 {
        t = t0;
      }
    } else if blockers {
      // Floor pixels carry their shadow blocker in the upper 16 bits of g.sun:
      // the one the picture before had where this ray meets the floor (else
      // at the same screen position).
      blocker = g0.sun & 0xffff0000u;
      if d.z < -1e-4 && before.fwd.w < 1e20 {
        let ft = before.fwd.w / d.z;
        if ft > 0.0 && ft < 1e7 {
          let q = pixel_at(before, bf, d * ft - before.eye.xyz);
          if q.x >= 0 {
            let g = seen_at(u32(q.y) * before.width + u32(q.x));
            if (g.flags & UNFINISHED) == 0u && g.inst < 0 {
              blocker = g.sun & 0xffff0000u;
            }
          }
        }
      }
    }
  }
  // Stationary camera (e.g. animation playback): same screen pixel is already the exact guess.
  let same_cam = dot(before.eye.xyz, before.eye.xyz) < 1e-10 && dot(cam.fwd.xyz, before.fwd.xyz) > 0.99999;
  if same_cam {
    if (g0.flags & UNFINISHED) == 0u && g0.inst >= 0 {
      out = u32(g0.inst);
      blocker = g0.sun & 0xffff0000u;
    }
  } else {
    // (Once the pixel found repeats, so do its body and depth: nothing more to find.)
    var prev_q = vec2i(-1);
    for (var k = 0u; k < 2u; k++) {
      let q = pixel_at(before, bf, d * t - before.eye.xyz);
      if q.x < 0 || all(q == prev_q) {
        break;
      }
      prev_q = q;
      let qi = u32(q.y) * before.width + u32(q.x);
      let g = seen_at(qi);
      if (g.flags & UNFINISHED) != 0u {
        break;
      }
      if g.inst < 0 {
        break;
      }
      out = u32(g.inst);
      blocker = g.sun & 0xffff0000u;
      let t_new = dot(before.eye.xyz + dir_of(before, vec2u(q)) * depth_at(qi), d);
      // (Within a hundredth of the depth guessed: the next look finds the same.)
      let near_same = abs(t_new - t) <= 0.01 * max(t, 1e-3);
      t = t_new;
      if !(t > 0.0) || (k == 0u && near_same) {
        break;
      }
    }
  }
  // When `cam.right.w == 1.0` (< 65535 instances), pack both eye guess (low 16 bits, +1)
  // and shadow blocker guess (high 16 bits, +1) into the same r32uint texel (0 extra VRAM).
  var packed = out;
  if blockers {
    let eye_lo = select(0u, out + 1u, out < 65535u);
    packed = eye_lo | blocker;
  }
  textureStore(seeds, vec2i(id.xy), vec4u(packed, 0u, 0u, 0u));
}
