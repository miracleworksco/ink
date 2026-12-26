// Pass 5, every pixel: its colour. The surface the earlier passes found (or
// the floor), its look, whether it sees the lamp (lamp.wgsl), the open sky by
// formula, the clear walls in front, the tone curve. The light is
// the C++ look's light.h's (in git), formula for formula, for the frame `one` draws with
// flags mcwsg and no jitter (the lamp is then one point: a sharp shadow).
@group(0) @binding(25) var<storage, read> veil: array<Veil>;
// image[0..lay.sum_at]: RGBA8 pixels (alpha 0: not drawn, unfinished; its colour is an
// older picture's); image[lay.sum_at..]: vec4f resting sum (4 words/pixel), or in a browser's
// moving picture (`//W:`, sample 0, no sum) what the display's history keys each pixel by:
// 2 words a pixel (web/src/display.wgsl `hit_of`).
@group(0) @binding(26) var<storage, read_write> image: array<u32>;
//I: @group(0) @binding(28) var studio_env: texture_cube<f32>;
//I: @group(0) @binding(29) var studio_samp: sampler;
//G: // The floor's ambient shade (lit/ground.wgsl): a map of the floor under the
//G: // model, `half` each way from `centre`, of how much of the studio's light
//G: // what stands on it and hangs over it keeps off each place.
//G: struct Ground {
//G:   centre: vec2f,
//G:   half: f32,
//G:   floor: f32,
//G: }
//G: @group(0) @binding(33) var<uniform> ground_map: Ground;
//G: @group(0) @binding(30) var ground_shade: texture_2d<f32>;
//G: const FLOOR_KEY: f32 = 0.52;
//G: fn ground_shade_at(p: vec3f) -> f32 {
//G:   let uv = (cam.eye.xy + p.xy - ground_map.centre) / (2.0 * ground_map.half) + 0.5;
//G:   // (None past the map's edge, and none of its last texels' smeared beyond it.)
//G:   let off = max(abs(uv.x - 0.5), abs(uv.y - 0.5));
//G:   if !(off < 0.5) {
//G:     return 0.0;
//G:   }
//G:   let kept = textureSampleLevel(ground_shade, studio_samp, uv, 0.0).r * (1.0 - smoothstep(0.44, 0.5, off));
//G:   // (Slightly tighter contact curve: parts touching the sweep anchor firmly while overhead parts stay soft.)
//G:   return 1.0 - pow(clamp(1.0 - kept, 0.0, 1.0), 1.85);
//G: }

fn sum_load(i: u32) -> vec4f {
  let b = lay.sum_at + 4u * i;
  return vec4f(bitcast<f32>(image[b]), bitcast<f32>(image[b + 1u]), bitcast<f32>(image[b + 2u]), bitcast<f32>(image[b + 3u]));
}
fn sum_store(i: u32, v: vec4f) {
  let b = lay.sum_at + 4u * i;
  image[b] = bitcast<u32>(v.x);
  image[b + 1u] = bitcast<u32>(v.y);
  image[b + 2u] = bitcast<u32>(v.z);
  image[b + 3u] = bitcast<u32>(v.w);
}
//W: // What the display (web/src/display.wgsl `hit_of`) keys pixel `i`'s
//W: // history by: its solid hit, or the front of its veil where nothing solid
//W: // shows through it or the veil hides most of it (a solid behind clear
//W: // glass keeps its own parallax), as depth and instance (1e30, -1: none; an
//W: // unfinished pixel, none), so it reads two words a pixel, not the G-buffer
//W: // and the veil.
//W: const VEIL_KEY_TINT: f32 = 0.5;
//W: fn src_meta(i: u32, g: G) {
//W:   var t = 1e30;
//W:   var inst = -1;
//W:   // A packed guess shares the display hit. A missing answer or a veil in place of
//W:   // the solid hit needs the original G-buffer instead (reproj_seed.wgsl).
//W:   var blocker = 0xffff0000u;
//W:   if (g.flags & UNFINISHED) == 0u {
//W:     t = g.t;
//W:     inst = g.inst;
//W:     blocker = g.sun & 0xffff0000u;
//W:     if (g.flags & 1u) != 0u {
//W:       let vt = veil[i].front_t;
//W:       let vi = veil[i].front_inst;
//W:       let tint = veil[i].tint;
//W:       if vi >= 0 && (inst < 0 || (vt < t && max(tint.x, max(tint.y, tint.z)) < VEIL_KEY_TINT)) {
//W:         t = vt;
//W:         blocker = 0xffff0000u;
//W:         inst = vi & ~i32(UNSURE_HIT | VEIL_EXIT);
//W:       }
//W:     }
//W:     if inst < 0 {
//W:       t = 1e30;
//W:     }
//W:   }
//W:   image[lay.sum_at + 2u * i] = bitcast<u32>(t);
//W:   image[lay.sum_at + 2u * i + 1u] = select(bitcast<u32>(inst), u32(inst + 1) | blocker, cam.right.w == 1.0);
//W: }
fn sky_rough_at(idx: u32) -> vec3f {
  return bitcast<vec3f>(tables[(lay.sky >> 2u) + idx].xyz);
}

const PI: f32 = 3.14159265;
// The lamp is a little warm against the sky's blue, as daylight is.
const WARM: vec3f = vec3f(1.0, 0.95, 0.86);

struct Surf {
  p: vec3f,  // from the eye
  n: vec3f,
  base: vec3f,
  metal: f32,
  rough: f32,
  // A grain's lines (`grained`): along `t`, the mirror part blurred across
  // them by `-aniso` more and along them by as much less. 0: no lines.
  t: vec3f,
  aniso: f32,
}

// How a surface returns light arriving along l towards the eye along v: a
// matte part (not for metals) plus a mirror part blurred by roughness (GGX,
// Smith, Schlick).
fn returns(s: Surf, v: vec3f, l: vec3f) -> vec3f {
  let nl = dot(s.n, l);
  let nv_raw = dot(s.n, v);
  // (An eye straight down the lamp's ray from behind: no half-way direction.)
  let vl = v + l;
  let hh = dot(vl, vl);
  if nl <= 0.0 || nv_raw <= 0.0 || hh <= 1e-12 {
    return vec3f(0.0);
  }
  let nv = max(nv_raw, 1e-4);
  let nl_s = max(nl, 1e-4);
  let h = vl * inverseSqrt(hh);
  let nh = dot(s.n, h);
  let vh = max(dot(v, h), 0.0);
  let a = s.rough * s.rough;
  let a2 = a * a;
  let q = nh * nh * (a2 - 1.0) + 1.0;
  var D = a2 / (PI * q * q);
  var Gs = 0.5 / (nl_s * sqrt(a2 + (1.0 - a2) * nv * nv) + nv * sqrt(a2 + (1.0 - a2) * nl_s * nl_s));
//B:   if s.aniso != 0.0 {
//B:     // (Burley's stretched GGX: brushed metal's highlight is a streak across its lines.)
//B:     let at = max(a * (1.0 + s.aniso), 1e-3);
//B:     let ab = max(a * (1.0 - s.aniso), 1e-3);
//B:     let b_ax = cross(s.n, s.t);
//B:     let w = vec3f(ab * dot(s.t, h), at * dot(b_ax, h), at * ab * nh);
//B:     let k = at * ab / dot(w, w);
//B:     D = at * ab * k * k / PI;
//B: //I:     let tv = dot(s.t, v);
//B: //I:     let bv = dot(b_ax, v);
//B: //I:     let tl = dot(s.t, l);
//B: //I:     let bl = dot(b_ax, l);
//B: //I:     let lv = nl_s * length(vec3f(at * tv, ab * bv, nv));
//B: //I:     let ll = nv * length(vec3f(at * tl, ab * bl, nl_s));
//B: //I:     Gs = 0.5 / max(lv + ll, 1e-5);
//B:   }
  let fr = pow5(1.0 - vh);
  let f0 = f0_of(s);
  let F = f0 + (vec3f(1.0) - f0) * fr;
  var matte = s.base * ((1.0 - s.metal) / PI);
//I:   // (What the mirror part returns of this light the matte part cannot,
//I:   // plus Disney/Burley rough-diffuse retro-reflection for matte plastics, rubber and FR-4.)
//I:   let fd90 = 0.5 + 2.0 * s.rough * vh * vh;
//I:   let fd = (1.0 + (fd90 - 1.0) * pow5(1.0 - nl_s)) * (1.0 + (fd90 - 1.0) * pow5(1.0 - nv));
//I:   matte *= (vec3f(1.0) - F) * fd;
  return (matte + F * (D * Gs)) * nl;
}
// Mirror strength over all directions, without rays (Karis's fit): f0
// times x, plus y.
fn sheen_ab(s: Surf, v: vec3f) -> vec2f {
  let nv = max(dot(s.n, v), 0.0);
  let r = s.rough;
  let c0 = 1.0 - r;
  let c1 = -0.0275 * r + 0.0425;
  let c2 = -0.572 * r + 1.04;
  let c3 = 0.022 * r - 0.04;
  let a004 = min(c0 * c0, exp2(-9.28 * nv)) * c0 + c1;
  return vec2f(-1.04 * a004 + c2, 1.04 * a004 + c3);
}
//I: // What a clear coat (`shade`'s, over paint and anodising) returns of light
//I: // arriving along l towards the eye along v: `returns` for a smooth
//I: // dielectric of no colour (f0 0.04, no matte part, no grain), to the bit.
//I: fn coat_returns(n: vec3f, v: vec3f, l: vec3f, rough: f32) -> f32 {
//I:   let nl = dot(n, l);
//I:   let nv_raw = dot(n, v);
//I:   let vl = v + l;
//I:   let hh = dot(vl, vl);
//I:   if nl <= 0.0 || nv_raw <= 0.0 || hh <= 1e-12 {
//I:     return 0.0;
//I:   }
//I:   let nv = max(nv_raw, 1e-4);
//I:   let nl_s = max(nl, 1e-4);
//I:   let h = vl * inverseSqrt(hh);
//I:   let nh = dot(n, h);
//I:   let a = rough * rough;
//I:   let a2 = a * a;
//I:   let q = nh * nh * (a2 - 1.0) + 1.0;
//I:   let D = a2 / (PI * q * q);
//I:   let Gs = 0.5 / (nl_s * sqrt(a2 + (1.0 - a2) * nv * nv) + nv * sqrt(a2 + (1.0 - a2) * nl_s * nl_s));
//I:   let F = 0.04 + 0.96 * pow5(1.0 - max(dot(v, h), 0.0));
//I:   return F * (D * Gs) * nl;
//I: }
//I: // An edge's light. A real part's edges are broken (a file's pass, a tumble,
//I: // a small chamfer): a sliver of surface that turns from one face to the next
//I: // and so mirrors some softbox whichever way its faces point, and at an
//I: // outline turns edge-on to the eye, where every material is a mirror. It is
//I: // what draws a dark part's form in a photograph. The exact shape has none,
//I: // so the shading gives each sharp edge a break of EDGE_MM, as much of it as
//I: // a pixel holds (close up: all of the pixel; a whole machine in view: next
//I: // to none), from the four pixels beside this one, never the shape, its hits
//I: // or its shadows:
//I: // - a fold outwards whose two faces show (found from its left and upper
//I: //   side: a pixel wide): the normal turned to the fold's middle;
//I: // - an outline (the next pixel's surface is another part's behind, or
//I: //   none): some of the light from behind the part, which the break's last
//I: //   turn mirrors (`RIM`);
//I: // - a fold inwards, or a part just in front: dimmed, as the bottom of a
//I: //   corner is.
//I: const EDGE_MM: f32 = 0.35;
//I: // How much of the studio behind it an outline's pixel mirrors. A look, not
//I: // a measure: Schlick's rise over what shows of a round break of EDGE_MM is
//I: // a tenth or so, over a third of the break's width.
//I: const RIM: f32 = 0.22;
//I: struct Edge {
//I:   n: vec3f,     // a fold outwards: the other face's normal (towards the eye)
//I:   ridge: f32,   // and how sharp it is, 0 to 1
//I:   rim: vec2f,   // an outline: the pixels' steps out of the part across it, added up (whole numbers)
//I:   crease: f32,  // a fold inwards, a part just in front: how much, 0 to 1
//I:   lamp: bool,   // the fold's other face sees the lamp
//I: }
//I: fn edge_at(px: vec2u, p: vec3f, n: vec3f, d: vec3f, inst: i32, t: f32) -> Edge {
//I:   var e = Edge(vec3f(0.0), 0.0, vec2f(0.0), 0.0, false);
//I:   let tol = 4.0 * select(t, cam.eye.w, cam.eye.w > 0.0) * cam.scale / f32(cam.height);
//I:   // (How far over the floor, where there is one: a part meets it in a fold inwards.)
//I:   let over = select(1e30, abs(cam.eye.z + p.z - lit.sky_e.w), (lit.flags & GROUND) != 0u);
//I:   // (`pixel_dir`'s ray before it is made a unit, and a pixel's step of it each way.)
//I:   let fx = (2.0 * (f32(px.x) + 0.5) / f32(cam.width) - 1.0) * cam.aspect * cam.scale;
//I:   let fy = (1.0 - 2.0 * (f32(px.y) + 0.5) / f32(cam.height)) * cam.scale;
//I:   let dd = cam.fwd.xyz + cam.right.xyz * fx + cam.up.xyz * fy;
//I:   let sx = cam.right.xyz * (2.0 * cam.aspect * cam.scale / f32(cam.width));
//I:   let sy = cam.up.xyz * (-2.0 * cam.scale / f32(cam.height));
//I:   let facing = max(abs(dot(n, d)), 0.25);
//I:   // (A band of rows drawn a submission at a time: the rows under it are an
//I:   // older picture's until theirs is, unless every band has already filled gbuf.)
//I:   let y_end = i32(select(cam.height, min(round.y0 + round.rows, cam.height), round.listed == 0u && (round.spare.x & ROUND_GBUF_READY) == 0u));
//I:   for (var k = 0u; k < 4u; k++) {
//I:     let off = vec2i(select(0, 1 - i32(k & 2u), (k & 1u) == 0u), select(0, 1 - i32(k & 2u), (k & 1u) != 0u));
//I:     let q = vec2i(px) + off;
//I:     if q.x < 0 || q.y < 0 || q.x >= i32(cam.width) || q.y >= y_end {
//I:       continue;
//I:     }
//I:     let Q = &gbuf[u32(q.y) * cam.width + u32(q.x)];
//I:     if ((*Q).flags & UNFINISHED) != 0u {
//I:       continue;
//I:     }
//I:     let hop = vec2f(off);
//I:     if (*Q).inst < 0 {
//I:       // (Nothing solid: the backdrop, or the floor.)
//I:       if over < 2.0 * tol {
//I:         e.crease = 1.0;
//I:       } else {
//I:         e.rim += hop;
//I:       }
//I:       continue;
//I:     }
//I:     let dq0 = dd + sx * hop.x + sy * hop.y;
//I:     let dq = select(dq0 * inverseSqrt(dot(dq0, dq0)), d, cam.eye.w > 0.0);
//I:     let tq = (*Q).t;
//I:     var nq = vec3f((*Q).nx, (*Q).ny, (*Q).nz);
//I:     nq = select(nq, -nq, dot(nq, dq) > 0.0);
//I:     let dp = select(dq * tq - p, d * (tq - t) + (sx * hop.x + sy * hop.y) * cam.eye.w, cam.eye.w > 0.0);
//I:     // (Two faces that meet between the pixels: each point within a pixel
//I:     // or two, as the other face shows it, of the other's plane. Else one
//I:     // is in front of the other.)
//I:     if abs(dot(dp, n)) * max(abs(dot(nq, dq)), 0.25) <= tol && abs(dot(dp, nq)) * facing <= tol {
//I:       let sharp = smoothstep(0.03, 0.3, 1.0 - dot(n, nq));
//I:       if dot(dp, nq - n) <= 0.0 {
//I:         e.crease = max(e.crease, sharp);
//I:       } else if k < 2u && (*Q).inst == inst && sharp > e.ridge {
//I:         let sun = (*Q).sun & LAMP_MASK;
//I:         e.ridge = sharp;
//I:         e.n = nq;
//I:         e.lamp = ((lit.flags & SHADOW) == 0u || (sun != 0u && sun != 3u)) && dot(nq, lit.sun.xyz) > 0.0;
//I:       }
//I:     } else if tq > t {
//I:       // (Behind it the part itself, a bore's far wall, a seam's floor: no
//I:       // studio's light comes round from there.)
//I:       if (*Q).inst != inst {
//I:         e.rim += hop;
//I:       }
//I:     } else {
//I:       // (Within 6 mm in front: a plate on a plate, a screw's head on its seat.)
//I:       e.crease = max(e.crease, 0.6 * (1.0 - smoothstep(0.0, 6.0, t - tq)));
//I:     }
//I:   }
//I:   return e;
//I: }
// Where a pixel's paint is read, in its body's millimetres (the frame its
// paint is written in): where the ray meets the body (the eye and the ray in
// the body's grid units, `insts`, as the first pass put them), then `inward`
// mm into the material, against the normal `n` that faces the eye.
//
// Not at the hit itself, which is on either side of the surface: a crossing
// is closed to within 2 µm (the browser's moving picture, cross_sampling.wgsl
// `cross_fast`). Over a face two pieces of a paint end on (a heatsink cut by
// the shroud's cap, both topped at one height) the two are equally near, and
// the paint (std.ink `paint`) is the heatsink's; just under it, the cap's.
// Read at the hit, the face was one or the other pixel by pixel: rings. Just
// inside, the point is in one piece and out of the other by twice `inward`.
fn paint_point(g: G, d: vec3f, n: vec3f, inward: f32) -> vec3f {
  let I = &insts[u32(g.inst)];
  let og = vec3f((*I).m0.w, (*I).m1.w, (*I).m2.w) + vec3f(dot((*I).m0.xyz, pixel_origin), dot((*I).m1.xyz, pixel_origin), dot((*I).m2.xyz, pixel_origin));
  let dg = vec3f(dot((*I).m0.xyz, d), dot((*I).m1.xyz, d), dot((*I).m2.xyz, d));
  let ng = vec3f(dot((*I).m0.xyz, n), dot((*I).m1.xyz, n), dot((*I).m2.xyz, n)) * (*I).unit.xyz;
  return (*I).lo.xyz + (og + dg * g.t) * (*I).unit.xyz - ng * (inward * inverseSqrt(max(dot(ng, ng), 1e-30)));
}
// How far in the paint is read (`paint_point`): a tenth of a pixel, and at
// least 4 µm: past a moving crossing's 2 µm and a single's rounding of a
// depth far from the eye (a resting picture's hits are within nanometres:
// tests/lit.rs `pieces_ending_on_one_face_paint_it_one_colour`), and far
// under any piece drawn to be seen (a fan's blade is half a millimetre).
fn paint_inward(t: f32) -> f32 {
  return max(0.004, 0.1 * select(t, cam.eye.w, cam.eye.w > 0.0) * 2.0 * cam.scale / f32(cam.height));
}

// A look's seventh number (looks.rs `Finish`): its grain (bits 0..2; the
// body's axis it follows, 2..4; how steep, 4..12) and the light it gives of
// itself (12..24: common.wgsl `glow_of`).
const GRAIN: u32 = 3u;
// A lattice point's height in -1..1.
fn grain_hash(c: vec3i) -> f32 {
  let h = bitcast<vec3u>(c) * vec3u(73856093u, 19349663u, 83492791u);
  var x = h.x ^ h.y ^ h.z;
  x = (x ^ (x >> 16u)) * 0x7feb352du;
  x = (x ^ (x >> 15u)) * 0x846ca68bu;
  x = x ^ (x >> 16u);
  return f32(x >> 8u) * (2.0 / 16777216.0) - 1.0;
}
// How smooth noise slopes at x, from the eight lattice points round x
// (Quilez's value noise's derivatives; the grain wants no height).
fn grain_slope(x: vec3f) -> vec3f {
  let i = floor(x);
  let f = x - i;
  let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
  let du = 30.0 * f * f * (f * (f - 2.0) + 1.0);
  let c = vec3i(i);
  let a = grain_hash(c);
  let b = grain_hash(c + vec3i(1, 0, 0));
  let cc = grain_hash(c + vec3i(0, 1, 0));
  let d = grain_hash(c + vec3i(1, 1, 0));
  let e = grain_hash(c + vec3i(0, 0, 1));
  let ff = grain_hash(c + vec3i(1, 0, 1));
  let g = grain_hash(c + vec3i(0, 1, 1));
  let h = grain_hash(c + vec3i(1, 1, 1));
  let k1 = b - a;
  let k2 = cc - a;
  let k3 = e - a;
  let k4 = a - b - cc + d;
  let k5 = a - cc - e + g;
  let k6 = a - b - e + ff;
  let k7 = -a + b + cc - d + e - ff - g + h;
  return du * vec3f(
    k1 + k4 * u.y + k6 * u.z + k7 * u.y * u.z,
    k2 + k5 * u.z + k4 * u.x + k7 * u.z * u.x,
    k3 + k6 * u.x + k5 * u.y + k7 * u.x * u.y,
  );
}
// A grain (looks.rs `GRAINS`) turns the shading's normal, never the shape:
// the hit, its shadow and its occlusion stay the exact surface's. Brushed:
// fine lines along the body's axis; turned: rings around it; blasted: an
// even stipple. Two scales of it, each faded out as it nears a pixel's
// width on the surface (what it would alias into; wider where the surface
// turns away from the eye), its slopes then a little more roughness. Lines
// blur the mirror across them (`Surf.aniso`).
fn grained(s: ptr<function, Surf>, g: G, d: vec3f, t: f32, finish: u32) {
  let kind = finish & GRAIN;
  let ax = (finish >> 2u) & 3u;
  let steep = f32((finish >> 4u) & 255u) * (0.25 / 255.0);
  let period = select(select(0.12, 0.18, kind == 2u), 0.15, kind == 1u);
  // (A pixel's width where the ray lands, stretched along the surface as it
  // turns away: up to ten times, past which the grain is gone anyway.)
  let facing = max(abs(dot((*s).n, d)), 0.1);
  let pixel = max(select(t, cam.eye.w, cam.eye.w > 0.0) * 2.0 * cam.scale / f32(cam.height) / facing, 1e-7);
  let ii = u32(g.inst);
  var n = normalize((*s).n);
  var axis = vec3f(0.0);
  // Both scales already under a pixel (the second is finer still): no slope,
  // all of it roughness, and the body's place and axes unread (the many
  // pixels of a whole model in view): what the loop below gives with every
  // `keep` 0, to the bit.
  let amp1 = steep * 0.6;
  var lost = steep * steep + amp1 * amp1;
  if period <= pixel {
    if kind != 3u {
      // (Only the one axis the lines follow: a row of `insts`' map to its grid.)
      if ax == 0u {
        axis = insts[ii].m0.xyz;
      } else if ax == 1u {
        axis = insts[ii].m1.xyz;
      } else {
        axis = insts[ii].m2.xyz;
      }
      axis = normalize(axis);
    }
  } else {
    let I = &insts[ii];
    let e = select(select(vec3f(0.0, 0.0, 1.0), vec3f(0.0, 1.0, 0.0), ax == 1u), vec3f(1.0, 0.0, 0.0), ax == 0u);
    // (A body's axes where the eye is: the rows of `insts`' map to its grid.)
    let r0 = normalize((*I).m0.xyz);
    let r1 = normalize((*I).m1.xyz);
    let r2 = normalize((*I).m2.xyz);
    axis = r0 * e.x + r1 * e.y + r2 * e.z;
    // Brushed: slow along the axis; turned: slow across it.
    let stretch = select(select(vec3f(1.0), mix(vec3f(0.025), vec3f(1.0), e), kind == 2u), mix(vec3f(1.0), vec3f(0.025), e), kind == 1u);
    // (`body_point`, from the one read of the body above.)
    let og = vec3f((*I).m0.w, (*I).m1.w, (*I).m2.w) + vec3f(dot((*I).m0.xyz, pixel_origin), dot((*I).m1.xyz, pixel_origin), dot((*I).m2.xyz, pixel_origin));
    let dg = vec3f(dot((*I).m0.xyz, d), dot((*I).m1.xyz, d), dot((*I).m2.xyz, d));
    let bp = (*I).lo.xyz + (og + dg * g.t) * (*I).unit.xyz;
    var slope = vec3f(0.0);
    lost = 0.0;
    var p = period;
    var amp = steep;
    for (var o = 0u; o < 2u; o++) {
      let keep = smoothstep(1.0, 3.0, p / pixel);
      if keep > 0.0 {
        slope += grain_slope(bp * stretch / p + f32(o) * 17.31) * stretch * (amp * keep);
      }
      lost += amp * amp * (1.0 - keep * keep);
      p *= 0.37;
      amp *= 0.6;
    }
    let gw = r0 * slope.x + r1 * slope.y + r2 * slope.z;
    n = normalize((*s).n - (gw - (*s).n * dot(gw, (*s).n)));
  }
  (*s).n = n;
  // (Lines' slopes are mostly their streak already: `Surf.aniso`, `streaked`.)
  (*s).rough = min(sqrt((*s).rough * (*s).rough + select(0.5, 0.15, kind != 3u) * lost), 1.0);
  if kind != 3u {
    let along = select(cross(axis, n), axis - n * dot(axis, n), kind == 1u);
    let l = length(along);
    if l > 0.2 {
      (*s).t = along / l;
      (*s).aniso = -0.55 * smoothstep(0.2, 0.5, l);
    }
  }
}

// What lines (`grained`) mirror: their grooves scatter the mirror across them
// (along `b`), so three mirrors fanned across the lines, each blurred as the
// surface is (sharper taps measured darker and gappier: three thin copies of a
// softbox, not one wide streak), each dimmed where it dips below the true
// surface `n0` (where it would see the part, not the sky) and the three then
// shared out again among those left: a silhouette keeps the centre's light.
// The centre's own dip is the caller's.
fn streaked(s: Surf, v: vec3f, n0: vec3f) -> vec3f {
  let b = cross(s.n, s.t);
  let spread = abs(s.aniso) * clamp(s.rough * 1.45, 0.11, 0.58);
  var sum = vec3f(0.0);
  var weight = 0.0;
  for (var k = -2; k <= 2; k++) {
    let frac = f32(k) * 0.5;
    let m = normalize(s.n + (frac * spread) * b);
    let d = m * (2.0 * dot(m, v)) - v;
    let under = clamp(1.0 + 1.2 * dot(d, n0), 0.0, 1.0);
    let kw = select(select(0.11, 0.22, abs(k) == 1), 0.34, k == 0);
    let w = kw * under * under;
    sum += mirrored(d, s.rough) * w;
    weight += w;
  }
  return sum / max(weight, 1e-4);
}
// The sky a part of roughness `r` mirrors in direction `d`, from the table
// (or the prefiltered HDR studio softbox cubemap when //I: is enabled: its
// faces are written for the very direction a lookup sends, studio_env.wgsl
// `cube_dir`).
fn mirrored(d: vec3f, r: f32) -> vec3f {
//I:   return textureSampleLevel(studio_env, studio_samp, d, clamp(r, 0.0, 1.0) * 6.0).rgb;
//I:   /*
  let hs = 361.0;
  let rs = 17.0;
  let u = clamp((asin(clamp(d.z, -1.0, 1.0)) / PI + 0.5) * (hs - 1.0), 0.0, hs - 1.0);
  let w = clamp(r, 0.0, 1.0) * (rs - 1.0);
  let j = min(u32(u), 359u);
  let k = min(u32(w), 15u);
  let fu = u - f32(j);
  let frac = w - f32(k);
  let base = select(17u * 361u, 0u, (lit.flags & GROUND) != 0u) + k * 361u + j;
  let a = mix(sky_rough_at(base), sky_rough_at(base + 1u), fu);
  let b = mix(sky_rough_at(base + 361u), sky_rough_at(base + 362u), fu);
  return mix(a, b, frac);
//I:   */
}
//I: fn studio_floor_base() -> vec3f {
//I:   if lay.spare0 == 1u { return vec3f(0.011, 0.013, 0.018); }
//I:   if lay.spare0 == 2u { return vec3f(0.52, 0.50, 0.47); }
//I:   return vec3f(0.72, 0.73, 0.75);
//I: }
//I: fn studio_backdrop(d: vec3f) -> vec3f {
//I:   let fb = studio_floor_base();
//I:   let base = (WARM * (lit.sun.w * lit.sun.z) + lit.sky_e.xyz) * (fb / PI);
//I:   let grad = clamp(d.z * 0.5 + 0.5, 0.0, 1.0);
//I:   let edge = select(POOL_EDGE, 0.72, lay.spare0 == 1u);
//I:   return base * (edge * mix(0.90, 1.08, grad));
//I: }
//I: // The pool of light a part stands in on the sweep: the floor a little
//I: // brighter under it and dimmer away from it, as far as where it has faded
//I: // into the backdrop (`faded`), which is as dim as the pool's edge. So the
//I: // part sits in the picture's brightest place and not in an even grey.
//I: const POOL_EDGE: f32 = 0.90;
//I: fn studio_pool(p: vec3f) -> f32 {
//I:   let q = cam.eye.xyz + p - lit.centre.xyz;
//I:   let x = min(1.0, sqrt(q.x * q.x + q.y * q.y) / lit.centre.w);
//I:   let edge = select(POOL_EDGE, 0.72, lay.spare0 == 1u);
//I:   let peak = select(1.06, 1.02, lay.spare0 == 1u);
//I:   return mix(peak, edge, smoothstep(0.08, 1.0, x));
//I: }
// The floor with nothing on it: the floor fades into this far away, so
// there is no horizon, only what the machine does to the floor.
fn backdrop() -> vec3f {
  return (WARM * (lit.sun.w * lit.sun.z) + lit.sky_e.xyz) * (0.42 / PI);
}
// Film-like roll-off (Narkowicz's fit of ACES), then the display's curve.
fn film(c: vec3f) -> vec3f {
  return clamp(c * (2.51 * c + 0.03) / (c * (2.43 * c + 0.59) + 0.14), vec3f(0.0), vec3f(1.0));
}
//I: // Studio PBR Neutral tone map (Khronos PBR Neutral + smooth AgX-style highlight
//I: // desaturation): preserves deep blacks on anodised aluminium and rubber without
//I: // milky lift, keeps exact hues on PETG/FR-4/anodising, and rolls bright metallic
//I: // speculars and LEDs cleanly to luminous white with zero hue skew.
//I: fn studio_neutral(lin: vec3f) -> vec3f {
//I:   var c = max(lin, vec3f(0.0));
//I:   let lo = min(c.x, min(c.y, c.z));
//I:   let offset = select(0.018, 0.45 * (lo - 6.25 * lo * lo), lo < 0.08);
//I:   c = max(c - vec3f(offset), vec3f(0.0));
//I:   let peak = max(c.x, max(c.y, c.z));
//I:   const START: f32 = 0.68;
//I:   if peak > START {
//I:     let d = 1.0 - START;
//I:     let new_peak = 1.0 - (d * d) / (peak + d - START);
//I:     c *= new_peak / peak;
//I:     let g = 1.0 - 1.0 / (0.15 * (peak - new_peak) + 1.0);
//I:     c = mix(c, vec3f(new_peak), g);
//I:   }
//I:   return clamp(c, vec3f(0.0), vec3f(1.0));
//I: }
fn curve(lin: vec3f) -> vec3f {
//I:   let x = studio_neutral(lin);
//I:   return select(1.055 * pow(x, vec3f(1.0 / 2.4)) - 0.055, 12.92 * x, x <= vec3f(0.0031308));
//I:   /*
  let x = film(lin);
  return select(1.055 * pow(x, vec3f(1.0 / 2.4)) - 0.055, 12.92 * x, x <= vec3f(0.0031308));
//I:   */
}

// The mirror's strength head on (Schlick's f0): a dielectric's 4%, a metal's own colour.
fn f0_of(s: Surf) -> vec3f {
  return vec3f(0.04) * (1.0 - s.metal) + s.base * s.metal;
}
// What surface `s` returns towards the eye along `v`: the lamp where it sees
// it (`sunlit`), the sky and the studio, less what its short rays found in
// the way (`sun`'s, `//A:`), and on the floor its map's shade (`//G:`).
// `n0`: the surface's own normal, which a grain turns `s.n` from (its coat
// lies on `n0`). `shadowed`: another part keeps the lamp off it. `blur`: the
// least roughness it mirrors the studio with (an edge's break).
fn shade_solid(s: Surf, v: vec3f, n0: vec3f, ground: bool, sunlit: bool, shadowed: bool, blur: f32, sun: u32) -> vec3f {
  var lamp = vec3f(0.0);
  if sunlit {
    lamp = returns(s, v, lit.sun.xyz);
  }
  // The sky as if nothing were in the way: its matte part and its mirror
  // part, blurred by the part's roughness.
  let k = 0.5 + 0.5 * s.n.z;
  var e = sky(vec3f(0.0, 0.0, -1.0)) * PI * (1.0 - k) + lit.sky_e.xyz * k;
//I:   // Studio floor bounce matches the actual studio sweep (dark sweep in Dark Studio,
//I:   // bright luminous sweep in Lightbox) instead of legacy daytime floor bounce.
//I:   let floor_e = (WARM * (lit.sun.w * max(lit.sun.z, 0.0)) + lit.sky_e.xyz) * studio_floor_base() * 0.85;
//I:   e = floor_e * (1.0 - k) + lit.sky_e.xyz * k;
  var diffuse = s.base * e * ((1.0 - s.metal) / PI);
//I:   if !ground {
//I:     let env_diff = mirrored(s.n, 1.0) * (0.55 * PI);
//I:     diffuse = s.base * mix(e, env_diff, 0.55) * ((1.0 - s.metal) / PI);
//I:   }
  let refl_dir = s.n * (2.0 * dot(s.n, v)) - v;
  var env_refl = vec3f(0.0);
//B:   if s.aniso != 0.0 {
//B:     env_refl = streaked(s, v, n0);
//B:   } else {
  var env_rough = s.rough;
//I:   env_rough = max(env_rough, blur);
  env_refl = mirrored(refl_dir, env_rough);
//B:   }
//B:   // (A mirror the grain turned below the true surface sees the part, not the sky.)
//B:   let under = clamp(1.0 + 1.2 * dot(refl_dir, n0), 0.0, 1.0);
//B:   env_refl *= under * under;
  let ab = sheen_ab(s, v);
  let f0 = f0_of(s);
  var reflection = (f0 * ab.x + vec3f(ab.y)) * env_refl;
//I:   if !ground {
//I:     // What the mirror part returns the matte part cannot: a matte
//I:     // surface's edges are not lit twice over (Karis's fit, f0 0.04).
//I:     // And what a rough metal returns in more than one bounce among its
//I:     // facets, which one GGX bounce leaves out and which keeps rough
//I:     // aluminium from going grey (Fdez-Aguera 2019).
//I:     diffuse *= 1.0 - (0.04 * ab.x + ab.y);
//I:     reflection *= vec3f(1.0) + f0 * (1.0 / max(ab.x + ab.y, 0.5) - 1.0);
//I:     // A thin clear coat over smooth paint and anodising, over any grain:
//I:     // its own sharp mirror and highlight, and what it mirrors the layer
//I:     // under it does not get. Fades out on bare metals so raw aluminium,
//I:     // steel, brass and copper keep full unattenuated metallic reflectance.
//I:     let w = 0.3 * (1.0 - smoothstep(0.2, 0.6, s.rough)) * (1.0 - 0.85 * smoothstep(0.7, 0.95, s.metal));
//I:     if w > 0.0 {
//I:       let coat_rough = max(s.rough * 0.35, 0.05);
//I:       let coat = (0.04 + 0.96 * pow5(1.0 - max(dot(n0, v), 0.0))) * w;
//I:       let rc = n0 * (2.0 * dot(n0, v)) - v;
//I:       diffuse *= 1.0 - coat;
//I:       reflection = reflection * (1.0 - coat) + mirrored(rc, coat_rough) * coat;
//I:       // (The lamp's light crosses the coat twice, in along l and out
//I:       // along v, and loses what it mirrors each way.)
//I:       let coat_l = (0.04 + 0.96 * pow5(1.0 - max(dot(n0, lit.sun.xyz), 0.0))) * w;
//I:       lamp *= (1.0 - coat) * (1.0 - coat_l);
//I:       if sunlit {
//I:         lamp += vec3f(coat_returns(n0, v, lit.sun.xyz, coat_rough) * w);
//I:       }
//I:     }
//I:   }
//I:   if !ground && shadowed {
//I:     // In another part's shadow: what keeps the lamp off a place keeps
//I:     // some of the studio's light off it too (it is near, and in the
//I:     // way of the sky by the lamp). Without rays of its own to say how
//I:     // much: 0.7 of it left, so the inside of a machine is dimmer than
//I:     // its outside and a shadow on a part is one. (A mirror's own, less:
//I:     // what it mirrors is one way, mostly not the way of the lamp.)
//I:     diffuse *= 0.7;
//I:     reflection *= mix(1.0, 0.7, smoothstep(0.08, 0.5, s.rough));
//I:   }
//A:   var occlusion = f32((sun >> AO_SHIFT) & 255u) * (0.8 / 255.0);
//A: //G:   // (The floor's shade is its map's alone, `ground_shade_at`: its short rays are not cast, ao.wgsl `ao_cast`.)
//A: //G:   occlusion = select(occlusion, 0.0, ground);
//A: //I:   if occlusion > 0.0 {
//A: //I:     let vis = clamp(1.0 - occlusion * 1.12, 0.0, 1.0);
//A: //I:     // Jimenez multi-bounce colored diffuse AO keeps crevices on anodised parts and PETG rich in hue.
//A: //I:     let ao_a = 2.0404 * s.base - vec3f(0.3324);
//A: //I:     let ao_b = -4.7951 * s.base + vec3f(0.6417);
//A: //I:     let ao_c = 2.7552 * s.base + vec3f(0.6903);
//A: //I:     let diff_ao = clamp(vis * (vis * (vis * ao_a + ao_b) + ao_c), vec3f(0.0), vec3f(1.0));
//A: //I:     // Lagarde/Frostbite specular occlusion darkens metallic crevices, heatsink fins, and bores realistically.
//A: //I:     let nv_ao = max(dot(s.n, v), 0.0);
//A: //I:     let spec_ao = clamp(pow(nv_ao + vis, exp2(-16.0 * s.rough - 1.0)) - 1.0 + vis, 0.0, 1.0);
//A: //I:     diffuse *= diff_ao;
//A: //I:     reflection *= mix(0.22, 1.0, mix(vis, spec_ao, 0.72));
//A: //I:   }
//A: //I:   /*
//A:   diffuse *= 1.0 - occlusion;
//A:   reflection *= 1.0 - occlusion * smoothstep(0.08, 0.65, s.rough);
//A: //I:   */
//G:   if ground {
//G:     // The sweep is lit as a photographer lights one: mostly by the
//G:     // studio from all round, the lamp only FLOOR_KEY of what it gives a
//G:     // part (the rest of its light on the floor comes from all round
//G:     // too: an open floor is as bright as it was). So the lamp's shadow
//G:     // is a light one, and what grounds a part is the soft shade under
//G:     // and round it: the studio's light the part itself keeps off.
//G:     // (Of the lamp's matte light alone: its highlight on a glossy floor is the lamp's.)
//G:     // (`dim`, not the pass's own name: web/src/shaders.ts `liveWgsl` keeps what a name reads.)
//G:     let dim = ground_shade_at(s.p);
//G:     // (The lamp's matte light as `returns` has it: less what the floor mirrors of it.)
//G:     let vl = v + lit.sun.xyz;
//G:     let matte = 0.96 * (1.0 - pow5(1.0 - max(dot(v, vl) * inverseSqrt(max(dot(vl, vl), 1e-12)), 0.0)));
//G:     let fill = s.base * (max(lit.sun.z, 0.0) * matte * (1.0 - FLOOR_KEY) / PI);
//G:     diffuse += fill * WARM * lit.sun.w;
//G:     if sunlit {
//G:       lamp = max(lamp - fill, vec3f(0.0));
//G:     }
//G:     diffuse *= 1.0 - dim;
//G:     reflection *= 1.0 - dim;
//G:     lamp *= 1.0 - 0.52 * dim;
//G:   }
//I:   if ground {
//I:     // (The pool: of the floor's matte light, and damped floor glare in Dark Studio so the
//I:     // obsidian sweep stays sleek without a bright grey circular spotlight blob.)
//I:     let pool = studio_pool(s.p);
//I:     diffuse *= pool;
//I:     lamp *= pool;
//I:     reflection *= select(1.0, 0.28, lay.spare0 == 1u);
//I:   }
  return lamp * WARM * lit.sun.w + diffuse + reflection;
}

//Y: // A group's painted pixels (`shade_pixel`): how many, each's place among
//Y: // them, and where they are put in `left`, all together.
//Y: var<workgroup> wg_paint_n: atomic<u32>;
//Y: var<workgroup> wg_paint_base: u32;
//Y: var<private> paint_k: u32 = 0xffffffffu;
@compute @workgroup_size(8, GROUP_SIZE / 8u)
fn shade(@builtin(global_invocation_id) id: vec3u, @builtin(local_invocation_index) lane: u32, @builtin(workgroup_id) wg: vec3u) {
  begin_group(lane, wg.x + 65536u * wg.y);
  // (This round's pixels, and not one left unfinished: common.wgsl `Round`.)
  let px = pixel_of(id);
  // When shade shares round 0 with trace, skip shading if any pixel was left
  // unfinished so edge_at only runs after every neighbour in gbuf is final.
  if BOUNDED && (round.spare.x & ROUND_DEFER_SHADE) != 0u && atomicLoad(&left[0]) != 0u {
    if id.x == 0u && id.y == 0u {
      atomicStore(&left[4], 1u);
    }
  } else if px.x != 0xffffffffu {
    shade_pixel(px);
  }
//Y:   // The group's painted pixels side by side in `left`, one count added for
//Y:   // them all: a group of `shade_paint` is then neighbours on the screen, which
//Y:   // mostly share a leaf of their paint, not the 64 that took a place first.
//Y:   // (A group's memory starts at 0.)
//Y:   workgroupBarrier();
//Y:   if lane == 0u {
//Y:     let n = atomicLoad(&wg_paint_n);
//Y:     if n > 0u {
//Y:       wg_paint_base = atomicAdd(&left[PAINTED], n);
//Y:     }
//Y:   }
//Y:   workgroupBarrier();
//Y:   if paint_k != 0xffffffffu {
//Y:     atomicStore(&left[LEFT_AT + wg_paint_base + paint_k], px.y * cam.width + px.x);
//Y:   }
  end_group();
}
//K: // The painted pixels a shade without paint left (`//Y:`, web/src/shader_plan.ts), 32 a
//K: // group and packed tight: the 2% of a picture that is painted, scattered, would
//K: // otherwise hold every group of the whole picture's shade to its slowest lane and
//K: // the paint's registers. 32, not 64: half the group's memory for the
//K: // interpreter's registers (interp.wgsl `F_LANES`), twice the groups a core
//K: // holds. Its groups are planned by `plan_paint` (plan_sheets.wgsl).
//K: @compute @workgroup_size(32)
//K: fn shade_paint(@builtin(local_invocation_index) lane: u32, @builtin(workgroup_id) wg: vec3u) {
//K:   let group = wg.x + 65535u * wg.y;
//K:   begin_group(lane, group);
//K:   let k = group * 32u + lane;
//K:   if k < atomicLoad(&left[PAINTED]) {
//K:     let i = atomicLoad(&left[LEFT_AT + k]);
//K:     shade_pixel(vec2u(i % cam.width, i / cam.width));
//K:   }
//K:   end_group();
//K: }
fn shade_pixel(px: vec2u) {
  let i = px.y * cam.width + px.x;
//W:   var stand_in = false;
  let g = gbuf[i];
//W:   if lit.sample == 0u {
//W:     src_meta(i, g);
//W:   }
  if (g.flags & UNFINISHED) != 0u {
    // (Not drawn in this submission; a later round draws it. The first
    // picture of a sum empties its sum, so nothing of another picture's is
    // left in it where none of this one's comes. Its colour, an older
    // picture's, is marked so: alpha 0.)
    image[i] &= 0x00ffffffu;
    if lit.sample == 1u {
      sum_store(i, vec4f(0.0));
    }
//W:     // (A browser's is presented as it is. So the samples that did finish; or
//W:     // else what was found behind the box it waits for, marked a stand-in:
//W:     // display.wgsl `STAND_IN`.)
//W:     let a = sum_load(i);
//W:     if lit.sample > 1u && a.w > 0.0 {
//W:       image[i] = pack4x8unorm(vec4f(a.xyz / a.w, 1.0));
//W:       return;
//W:     }
//W:     stand_in = true;
//W:   }
//W:   if (g.flags & UNFINISHED) != 0u && !stand_in {
    return;
  }
  let d = pixel_dir(px);
  let v = -d;
  let seen = seen(g, d);
  let hit = seen.hit;
  let ground = seen.ground;
  var s: Surf;
  s.n = seen.n;
  var finish = 0u;
  if ground {
    s.base = vec3f(0.42);
    s.metal = 0.0;
    s.rough = 0.9;
//I:     s.base = studio_floor_base();
//I:     s.rough = select(0.78, 0.38, lay.spare0 == 1u);
  } else if hit {
    let l = look_at(g.look);
//Y:     // Painted: left to `shade_paint`, which draws it with its paint after
//Y:     // this pass (one word a pixel, up from `LEFT_AT`: a browser's `left`
//Y:     // holds no pixel for a later round).
//Y:     if bitcast<u32>(l.spare.y) != 0u {
//Y:       paint_k = atomicAdd(&wg_paint_n, 1u);
//Y:       return;
//Y:     }
    s.base = l.base;
    s.metal = l.metal;
    s.rough = l.rough;
//K:     // Paint a field gives on a part drawn from its formula (src/shapes.rs):
//K:     // the look's eighth number is k + 1, part k's paint made shader code,
//K:     // run where the ray lands; a channel it does not give is the look's.
//K:     // Paid for first, a unit a step (and eight for its channels),
//K:     // as any work of a submission is (common.wgsl); refused, the pixel
//K:     // is drawn in a later round.
//K:     _ = geo_word(0u); // (bound whatever the paint reads: lit/mod.rs)
//K:     let kp = bitcast<u32>(l.spare.y);
//K:     if kp != 0u {
//K:       let bp = paint_point(g, d, seen.n, paint_inward(seen.t));
//K:       // (Unbounded, a browser's: nothing to pay, nothing refused.)
//K:       if BOUNDED {
//K:         let cost = changing_units(changing_paint_steps(kp - 1u, bp), 1u) + 8u;
//K:         begin_work();
//K:         while !spend(cost) && more_work() {
//K:         }
//K:         end_work(i);
//K:         if ran_out() {
//K:           image[i] &= 0x00ffffffu;
//K:           if lit.sample == 1u {
//K:             sum_store(i, vec4f(0.0));
//K:           }
//K:           return;
//K:         }
//K:       }
//K:       let c = changing_paint(kp - 1u, bp);
//K:       let rgb = linear(clamp(vec3f(c[0], c[1], c[2]), vec3f(0.0), vec3f(1.0)));
//K:       s.base = select(s.base, rgb, vec3<bool>(c[0] > -1e29, c[1] > -1e29, c[2] > -1e29));
//K:       s.metal = select(s.metal, clamp(c[3], 0.0, 1.0), c[3] > -1e29);
//K:       s.rough = select(s.rough, max(clamp(c[4], 0.0, 1.0), 0.08), c[4] > -1e29);
//K:     }
    finish = u32(l.spare.x);
//B:     if (finish & GRAIN) != 0u {
//B:       grained(&s, g, d, seen.t, finish);
//B:     }
  }
  s.p = pixel_origin + d * seen.t;
  var c = backdrop();
//I:   c = studio_backdrop(d);
//I:   var edge = Edge(vec3f(0.0), 0.0, vec2f(0.0), 0.0, false);
//I:   var edge_cover = 0.0;
//I:   if hit && !ground {
//I:     // (How much of the pixel a break of EDGE_MM is.)
//I:     edge_cover = clamp(EDGE_MM * f32(cam.height) / max(select(seen.t, cam.eye.w, cam.eye.w > 0.0) * 2.0 * cam.scale, 1e-6), 0.0, 1.0);
//I:     edge = edge_at(px, s.p, seen.n, d, g.inst, seen.t);
//I:   }
  if hit {
    // The lamp, unless the lamp pass found something solid between it and
    // here, or the true surface faces away from it: the lamp pass sends no
    // ray from there (2), and a grain may turn the shading's normal to it.
    // (Without shadows, SHADOW unset, nothing is shadowed: quality.ts's `performance`.)
    let lighting = g.sun;
    var direct = lighting;
    direct &= LAMP_MASK;
//W:     // (No lamp's ray was sent from what stands in: it is not in a shadow.)
//W:     if stand_in {
//W:       direct = 1u;
//W:     }
    let shadowed = (lit.flags & SHADOW) != 0u && (direct == 0u || direct == 3u);
    let sunlit = !shadowed && dot(seen.n, lit.sun.xyz) > 0.0;
    c = shade_solid(s, v, seen.n, ground, sunlit, shadowed, 0.0, lighting);
//I:     // A fold outwards: its break, `ridge` of the pixel, shaded as a face at
//I:     // the fold's middle (it mirrors every way between its faces' ways: a
//I:     // wide blur, and no grain's streak across it), lit where either face
//I:     // sees the lamp, and mixed in as the share of the pixel it is: so a
//I:     // break keeps its light however coarsely the picture is drawn.
//I:     let ridge = edge.ridge * edge_cover;
//I:     let mid = seen.n + edge.n;
//I:     if ridge > 0.0 && dot(mid, mid) > 1e-6 {
//I:       var break_s = s;
//I:       break_s.n = normalize(mid);
//I:       break_s.aniso = 0.0;
//I:       let edge_blur = mix(0.42, 0.22, s.metal);
//I:       let lit_break = shade_solid(break_s, v, break_s.n, false, sunlit || edge.lamp, shadowed && !edge.lamp, edge_blur, lighting);
//I:       c = mix(c, lit_break, ridge);
//I:     }
//I:     if !ground {
//I:       c *= 1.0 - 0.36 * edge.crease * edge_cover;
//I:       // An outline's break turns edge-on to the eye, and mirrors the
//I:       // studio from behind the part, a little to the outline's side.
//I:       // (Not a round part's limb: its own shading has that already. Nor
//I:       // a pixel with outlines on opposite sides, which add up to none.)
//I:       let rl = dot(edge.rim, edge.rim);
//I:       let sharp = smoothstep(0.15, 0.5, dot(seen.n, v)) * edge_cover;
//I:       if rl > 0.5 && sharp > 0.0 {
//I:         let side = (cam.right.xyz * edge.rim.x - cam.up.xyz * edge.rim.y) * inverseSqrt(rl);
//I:         let rim_k = select(RIM, 0.30, lay.spare0 == 1u);
//I:         c += mirrored(normalize(d + side * 0.45), 0.28) * (vec3f(1.0) - f0_of(s)) * (rim_k * sharp);
//I:       }
//I:     }
    // Light of its own (an LED's lens): neither shadowed nor occluded.
    if finish >= 4096u {
      c += s.base * glow_of(finish);
    }
    if ground {
      let f = faded(s.p);
      var bg = backdrop();
//I:       bg = studio_backdrop(d);
      c = c * (1.0 - f) + bg * f;
    }
  }
  if (g.flags & 1u) != 0u {
    c = veil[i].glare + veil[i].tint * c;
  }
  // One very bright pixel is held to 20 (as `one` holds a sample).
  let m = max(c.x, max(c.y, c.z));
  if m > 20.0 {
    c = c * (20.0 / m);
  }
  // A single lens and grain pattern across the whole picture, even when drawn in tiles.
  var film_px = px;
  var film_size = vec2u(cam.width, cam.height);
//W:   if round.more.z != 0u {
//W:     film_px += round.more.xy;
//W:     film_size = round.more.zw;
//W:   }
//I:   // A lens's fall-off towards the picture's corners: clean bright sweep in Lightbox, subtle studio frame in Dark.
//I:   let vg = (vec2f(film_px) + 0.5) / vec2f(film_size) - 0.5;
//I:   let vig = select(0.05, 0.11, lay.spare0 == 1u);
//I:   c *= 1.0 - vig * smoothstep(0.08, 0.5, dot(vg, vg));
  var shown = curve(c * lit.exposure);
//W:   if stand_in {
//W:     image[i] = (pack4x8unorm(vec4f(shown, 0.0)) & 0x00ffffffu) | (1u << 24u);
//W:     return;
//W:   }
  // At rest the window draws the picture again from eyes moved by parts of
  // a pixel and shows the mean (view.rs): each pixel becomes the share of
  // it each thing covers, as the screen's colours are mixed.
  if lit.sample == 1u {
    sum_store(i, vec4f(shown, 1.0));
  } else if lit.sample > 1u {
    let a = sum_load(i) + vec4f(shown, 1.0);
    sum_store(i, a);
    shown = a.xyz / a.w;
  }
  // Rounded to the screen's 256 levels at a point of its own in each pixel
  // (interleaved gradient noise, Jimenez 2014), not always at the half: a
  // gradient that changes by one level over hundreds of pixels, as the floor
  // fading into the backdrop, is then a fine grain, not rings. The same in
  // every picture of a pixel, so the moving picture stays the resting one.
  var grain = fract(52.9829189 * fract(0.06711056 * f32(film_px.x) + 0.00583715 * f32(film_px.y)));
//W:   // (The browser's moving picture is rounded at the half: its display
//W:   // dithers it once, at the display's own size, display.wgsl; a grain here
//W:   // would be scaled up and dithered over again.)
//W:   if lit.sample == 0u {
//W:     grain = 0.5;
//W:   }
  let o = vec3u(clamp(255.0 * shown + grain, vec3f(0.0), vec3f(255.0)));
  image[i] = o.x | (o.y << 8u) | (o.z << 16u) | 0xff000000u;
}
