// The floor's ambient shade, from the slabs over it (lit/ground.wgsl
// `ground_cast`: the lowest and highest solid surface over each texel of the
// floor's map, as heights in the map's `half`s, so a texel's side is 2 / n).
// A place on the floor loses the studio's light from every way a slab stands
// in: along each of DIRS ways round it, each slab met is seen from its
// underside to its top, as sines squared of their heights above the horizon,
// between which lies the share of that way's light it keeps off level ground
// (a disc of radius r hung at height h over a place keeps r^2 / (r^2 + h^2)
// of it off: this, to the letter). The shares of the slabs along a way are
// put together as 32 bits, one a thirty-second of the way's light: an arm
// overhead and a foot on the floor keep off their own two shares, not all
// that lies between them. A slab is taken as solid from its underside to
// its top, which a part mostly is.
// No rays: the same map for the same model. A place is taken as no nearer a
// slab than a texel, and the map is smoothed over its neighbours after
// (`ground_smooth`): the shade is soft even where a rail lies a millimetre
// over the floor, where the truth is a line finer than the map's texels.

@group(0) @binding(1) var slab: texture_2d<f32>;
@group(0) @binding(2) var shade_out: texture_storage_2d<rgba16float, write>;

const DIRS: u32 = 32u;
const STEPS: u32 = 12u;
// A slab's low side at or past this: nothing over the texel (lit/ground.wgsl `GROUND_NONE`).
const NONE: f32 = 500.0;

// The bits of a way's 32 that a slab from `low` to `top` (heights) at a
// distance whose square is `d2` stands in. `turn`: where in a bit its
// edges fall, the way's own, so the ways together round no one way.
fn stands_in(low: f32, top: f32, d2: f32, turn: f32) -> u32 {
  let a = u32(clamp(32.0 * low * low / (low * low + d2) + turn, 0.0, 32.0));
  let b = u32(clamp(32.0 * top * top / (top * top + d2) + turn, 0.0, 32.0));
  if b <= a {
    return 0u;
  }
  return (0xffffffffu >> (32u - (b - a))) << a;
}

@compute @workgroup_size(8, 8)
fn ground_gather(@builtin(global_invocation_id) id: vec3u) {
  let n = vec2i(textureDimensions(slab));
  if i32(id.x) >= n.x || i32(id.y) >= n.y {
    return;
  }
  let c = vec2f(id.xy) + 0.5;
  let texel = 2.0 / f32(n.x);
  let own = textureLoad(slab, vec2i(id.xy), 0);
  // (The ways turned a little from texel to texel, interleaved gradient
  // noise: no spokes from a thin post, and `ground_smooth` smooths it.)
  let turn = fract(52.9829189 * fract(0.06711056 * c.x + 0.00583715 * c.y));
  var sum = 0u;
  for (var k = 0u; k < DIRS; k++) {
    let a = (f32(k) + turn) * (6.2831853 / f32(DIRS));
    let dir = vec2f(cos(a), sin(a));
    // Outside on either axis and stepping farther out: every tap is empty.
    if any(dir * own.zw > vec2f(0.0)) {
      continue;
    }
    let edge = fract(turn + f32(k) * 0.754877666);
    var bits = 0u;
    // (What is over the place itself, as if a texel off.)
    if own.x < NONE {
      bits = stands_in(own.x, own.y, texel * texel, edge);
    }
    // (Half as far again each step, begun at a distance of the way's own.)
    var d = 0.75 * pow(1.5, fract(f32(k) * 0.618034));
    for (var s = 0u; s < STEPS; s++) {
      let q = vec2i(floor(c + dir * d));
      if any(q < vec2i(0)) || any(q >= n) {
        break;
      }
      let sl = textureLoad(slab, q, 0).rg;
      if sl.x < NONE {
        bits |= stands_in(sl.x, sl.y, (d * d + 1.0) * texel * texel, edge);
      }
      d *= 1.5;
    }
    sum += countOneBits(bits);
  }
  textureStore(shade_out, vec2i(id.xy), vec4f(f32(sum) / f32(32u * DIRS), 0.0, 0.0, 1.0));
}

// The shade smoothed over five texels by five (1 4 6 4 1 each way), from the
// gather's texture (bound as `slab`) to the one the shade reads: the turned
// ways' grain gone, and a line a texel wide a soft one.
@compute @workgroup_size(8, 8)
fn ground_smooth(@builtin(global_invocation_id) id: vec3u) {
  let n = vec2i(textureDimensions(slab));
  if i32(id.x) >= n.x || i32(id.y) >= n.y {
    return;
  }
  var sum = 0.0;
  for (var j = -2; j <= 2; j++) {
    let wj = select(select(1.0, 4.0, abs(j) == 1), 6.0, j == 0);
    for (var i = -2; i <= 2; i++) {
      let wi = select(select(1.0, 4.0, abs(i) == 1), 6.0, i == 0);
      let q = clamp(vec2i(id.xy) + vec2i(i, j), vec2i(0), n - vec2i(1));
      sum += wi * wj * textureLoad(slab, q, 0).r;
    }
  }
  textureStore(shade_out, vec2i(id.xy), vec4f(sum / 256.0, 0.0, 0.0, 1.0));
}
