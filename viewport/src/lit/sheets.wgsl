// Pass 3, the pixels whose ray crossed a clear or ghosted body's bounds
// before whatever it hit: every clear face and every ghost's face on the
// way, laid over what is behind them nearest first. A set of rows is drawn a
// tile of 8 x 8 pixels a group, the tiles the eye's pass found such a pixel
// in (eye.wgsl; `sheets_tiled`, plan_sheets.wgsl): the rest of the picture
// starts no thread. A later round's listed pixels are `sheets`. At a clear
// face a little light mirrors off (more at a glancing angle; the sky by
// formula, `one`'s "quick" setting) and the rest goes on, tinted by its look
// (its paint where a field gives it: `//K:`). A clear body that glows (an
// LED's lens: looks.rs `Finish`) gives its look's colour times its glow where
// the ray goes into it, as a solid one does where it is seen (shade.wgsl).
// Thin sheets: no bending. A ghost's face (a body shown `InstanceMode::Ghost`,
// common.wgsl GHOSTED) is a faint grey-blue film, stronger where it turns away
// from the eye, so its outline reads and what is behind it shows through:
// ghosts behind ghosts, behind clear walls and in front of them each in their
// place, in every look (the plain look's veil holds ghosts alone). Neither
// casts a shadow: the lamp's rays walk the solid bodies only.
//
// A clear body's tree is walked once, front to back, and each of its boxes
// swept once (`sheet_walk`): every face in a box is taken from the box's one
// list of crossings, where the first-hit walk (shader.wgsl `instance`) would
// start again from the tree's root for each. What a face is stays that
// walk's: the first surface of the body from 0.001 mm past the last one
// (`one`'s numbers; more by what single precision holds the face's distance
// to: common.wgsl `held`, 0.03 mm at 71 m), so the crossings within that
// stretch are passed, as a walk started there would not see them. A body
// with a box of a part drawn from its formula goes on from there a face a
// walk (`//X:`: the march is `instance`'s).
//
// The nearest SHEETS_KEEP faces are kept (sixteen, each body walked for
// SHEETS_FACES faces), nearest first, and once all are, nothing as far as the
// farthest is looked for (`s_far`). A moving picture's are a resting one's
// (in singles alone: `FAST_F32`), so stopping shows no layer of glass that
// moving did not: with four kept and two a body, a competition robot's stacked and
// pocketed polycarbonate changed 5.4% of its clear pixels as the eye stopped,
// some by 184 of 255. A face within 0.002 mm of the last one kept of the same
// body is the same face (a body's faces are found in order along the ray).
//
// A body's faces along a ray alternate, into material and out of it, so a
// face that goes the same way as the one before it in that body is that
// face found again, and is passed. In single precision a surface is known
// to some tens of nanometres across it, which along a ray that meets it at
// a glancing angle is micrometres (at 2.5 degrees, 0.1 micrometres across
// is 2.3 along): the walk goes on 0.001 mm on, still within that, and
// finds the same crossing a few micrometres further, past the 0.002 mm
// that would have made it the same face. One frame of the GB300 counted
// such a face twice in 719 of 20,216 pixels looking down a hole of the
// test model's plate, a Radeon 8060S in 180 (tests/lit.rs, "down").
@group(0) @binding(25) var<storage, read_write> veil: array<Veil>;

// A ghost's film, as light: laid over the picture before its tone curve,
// it is what the curve makes the screen's grey-blue 0.42 0.52 0.68 (shade.wgsl
// `curve`, exposure 0.6). And how much of what is behind a face of it covers
// where it faces the eye and where it turns away: a ray crosses a ghost
// twice, in and out, the two the one film's 0.12 and 0.55 the window laid
// over the picture before.
const FILM: vec3f = vec3f(0.19, 0.27, 0.48);
const FACING: f32 = 0.07;
const EDGE: f32 = 0.36;

// Where a face `t` from the eye along `d` is in its body's millimetres (the
// frame its paint is written in), as shade.wgsl's `body_point`.
fn face_point(ii: u32, d: vec3f, t: f32) -> vec3f {
  let I = &insts[ii];
  let og = vec3f((*I).m0.w, (*I).m1.w, (*I).m2.w) + vec3f(dot((*I).m0.xyz, pixel_origin), dot((*I).m1.xyz, pixel_origin), dot((*I).m2.xyz, pixel_origin));
  let dg = vec3f(dot((*I).m0.xyz, d), dot((*I).m1.xyz, d), dot((*I).m2.xyz, d));
  return (*I).lo.xyz + (og + dg * t) * (*I).unit.xyz;
}

// A direction as two numbers and back (the octahedron's fold).
fn fold(n: vec3f) -> vec2f {
  let p = n.xy / (abs(n.x) + abs(n.y) + abs(n.z));
  let q = (vec2f(1.0) - abs(p.yx)) * select(vec2f(-1.0), vec2f(1.0), p >= vec2f(0.0));
  return select(p, q, n.z < 0.0);
}
fn unfold(p: vec2f) -> vec3f {
  var n = vec3f(p, 1.0 - abs(p.x) - abs(p.y));
  let back = max(-n.z, 0.0);
  n = vec3f(n.xy - back * select(vec2f(-1.0), vec2f(1.0), n.xy >= vec2f(0.0)), n.z);
  return normalize(n);
}

//NX: @compute @workgroup_size(8, 8)
//NX: fn sheets(@builtin(global_invocation_id) id: vec3u, @builtin(local_invocation_index) lane: u32, @builtin(workgroup_id) wg: vec3u) {
//Y:   forget_left(lane);
//NX:   begin_group(lane, wg.x + 65536u * wg.y);
//NX:   let px = pixel_of(id);
//NX:   if px.x != 0xffffffffu {
//NX:     sheets_pixel(px);
//NX:   }
//Y:   leave_pixels(lane);
//NX:   end_group();
//NX: }
//X: // Marching clear walls run 16 threads a group so `changing_slope`'s registers fit in
//X: // workgroup memory (`fw`, zero private scratch VRAM); each thread covers 2x2 of an 8x8 tile.
//X: // The 4 sub-pixels share one dynamic loop so drivers do not unroll `sheets_pixel` 4x-8x.
//X: @compute @workgroup_size(4, 4)
//X: fn sheets(@builtin(local_invocation_id) at: vec3u, @builtin(local_invocation_index) lane: u32, @builtin(workgroup_id) wg: vec3u, @builtin(num_workgroups) nw: vec3u) {
//X:   let wg_idx = wg.x + nw.x * wg.y;
//X:   begin_group(lane, wg_idx);
//X:   f_spill_tid = wg_idx * 16u + lane;
//X:   let listed = BOUNDED && round.listed != 0u;
//X:   let tx = (cam.width + 7u) >> 3u;
//X:   let blocks = select(tx * ((round.rows + 7u) >> 3u), (round.listed + 63u) >> 6u, listed);
//X:   let total = blocks * 4u;
//X:   let step_block = group_stride(4u, nw) - 3u;
//X:   var s = wg_idx * 4u;
//X:   while s < total {
//X:     let g = s >> 2u;
//X:     let sub = s & 3u;
//X:     var q: vec3u;
//X:     if listed {
//X:       let local = sub * 16u + lane;
//X:       q = vec3u(g * 8u + (local & 7u), local >> 3u, 0u);
//X:     } else {
//X:       q = vec3u((g % tx) * 8u + at.x * 2u + (sub & 1u), (g / tx) * 8u + at.y * 2u + (sub >> 1u), 0u);
//X:     }
//X:     let px = pixel_of(q);
//X:     if px.x != 0xffffffffu {
//X:       sheets_pixel(px);
//X:     }
//X:     s += select(1u, step_block, sub == 3u);
//X:   }
//X:   end_group();
//X: }
// Where the pixels a `sheets_tiled` leaves to `sheets_left` or `sheets_paint` are put in `left`: past the ones left for a
// later round, where there are such (a browser's has none).
fn left_at() -> u32 {
  return LEFT_AT + select(0u, cam.width * cam.height, BOUNDED);
}
//Y: // A group's pixels whose ray crossed a painted clear body, or met a box drawn
//Y: // from its formula (`sheets_trace`): how many, each's place among them, its
//Y: // pixel index, and where they are put in `left`, all together (as
//Y: // shade.wgsl's `//Y:` does for `shade_paint`).
//Y: var<workgroup> wg_sheet_n: atomic<u32>;
//Y: var<workgroup> wg_sheet_base: u32;
//Y: var<private> sheet_k: u32 = 0xffffffffu;
//Y: var<private> sheet_px: u32 = 0u;
//Y: // (The window's groups' memory begins as whatever was in it: frame.rs `zero_initialize_workgroup_memory`. `begin_group`
//Y: // waits for this.)
//Y: fn forget_left(lane: u32) {
//Y:   if BOUNDED && lane == 0u {
//Y:     atomicStore(&wg_sheet_n, 0u);
//Y:   }
//Y: }
//Y: fn leave_pixels(lane: u32) {
//Y:   workgroupBarrier();
//Y:   if lane == 0u {
//Y:     let n = atomicLoad(&wg_sheet_n);
//Y:     if n > 0u {
//Y:       wg_sheet_base = atomicAdd(&left[PAINTED], n);
//Y:     }
//Y:   }
//Y:   workgroupBarrier();
//Y:   if sheet_k != 0xffffffffu {
//Y:     atomicStore(&left[left_at() + wg_sheet_base + sheet_k], sheet_px);
//Y:   }
//Y: }
//L: // The walk met a box of a part drawn from its formula, and ended there (`sheet_box`).
//L: var<private> sheet_marches: bool = false;
//L: var<private> sheet_marches_from: f32 = 0.0;
//L: fn leave_box(t: f32) -> bool {
//L:   sheet_marches = true;
//L:   sheet_marches_from = t;
//L:   return true;
//L: }
//L: // A ghost's boxes of a formula as they stand, the formula not run: one face where
//L: // the ray comes into the first of them, that covers what a way in and a way out
//L: // do on the whole. A moving picture's ghosts, and a resting one's past what a ray
//L: // may run (`cross_spent`).
//L: var<private> sheet_film: bool = false;
//L: // Past this many pixels left to the march a picture's ghosts are all drawn so: by the
//L: // pass that leaves them from then on, and those it had left by the march's. Or from
//L: // the first, where the picture is drawn in bands (ROUND_FILM), alike in each.
//L: // (The window's, whose rays are given their work a round at a time, never: at rest it marches every one.
//L: // Till the shaders that do are made, ROUND_FILM: nothing is left to them, and what is clear but no ghost is drawn as fitted.)
//L: fn film_alone() -> bool {
//L:   return BOUNDED && (round.spare.x & ROUND_FILM) != 0u;
//L: }
//L: // Nothing left to a pass still being made (a browser's first picture: ROUND_ALL_HERE). A clear part is in its shape and
//L: // place meanwhile: in its look's own colour where a field paints it, one face where the ray comes into a formula's boxes.
//L: fn all_here() -> bool {
//L:   return !BOUNDED && (round.spare.x & ROUND_ALL_HERE) != 0u;
//L: }
//L: fn left_most() -> u32 {
//L:   if BOUNDED {
//L:     return 0xffffffffu;
//L:   }
//L:   return select(300000u, 0u, (round.spare.x & ROUND_FILM) != 0u);
//L: }
//L: fn film_box(f: ptr<function, Faces>, ii: u32, t: f32, d: vec3f) -> bool {
//L:   if s_way == -1 {
//L:     return false;
//L:   }
//L:   s_way = -1;
//L:   let across = normalize(cross(d, select(vec3f(0.0, 0.0, 1.0), vec3f(1.0, 0.0, 0.0), abs(d.z) > 0.9)));
//L:   keep_face(f, t, 0.968 * across - 0.25 * d, ii, -1, d);
//L:   s_along = max(s_along, t);
//L:   s_faces++;
//L:   return s_faces >= select(SHEETS_FACES, 1u, one_layer());
//L: }
// A set of rows' (`round.listed` 0): group k draws the k-th tile the eye's
// pass listed, 65535 groups a row of the dispatch (plan_sheets.wgsl).
//NX: @compute @workgroup_size(8, 8)
//NX: fn sheets_tiled(@builtin(local_invocation_index) lane: u32, @builtin(workgroup_id) wg: vec3u) {
//Y:   forget_left(lane);
//NX:   begin_group(lane, wg.x + 65536u * wg.y);
//NX:   // (Of each block of 2 x 2 pixels, or 4 x 4, one alone where `spare.x` has it so (common.wgsl): a group is 4 or 16 tiles.)
//NX:   let coarse = select(0u, (round.spare.x >> 1u) & 3u, FAST_F32);
//NX:   let side = 3u - coarse;
//NX:   let block = lane & ((1u << (2u * side)) - 1u);
//NX:   let in_tile = vec2u(((block & ((1u << side) - 1u)) << coarse) + ((round.spare.x >> 3u) & 3u), ((block >> side) << coarse) + ((round.spare.x >> 5u) & 3u));
//NX:   let k = ((wg.x + 65535u * wg.y) << (2u * coarse)) + (lane >> (2u * side));
//NX:   // (As eye.wgsl put it: down from the end of `left`, clear of the pixels left.)
//NX:   if k < atomicLoad(&left[9]) && LEFT_AT + cam.width * cam.height + k < arrayLength(&left) {
//NX:     let tile = atomicLoad(&left[arrayLength(&left) - 1u - k]);
//NX:     let row = (tile >> 16u) * 8u + in_tile.y;
//NX:     let px = vec2u((tile & 0xffffu) * 8u + in_tile.x, round.y0 + row);
//NX:     if px.x < cam.width && row < round.rows && px.y < cam.height {
//NX:       sheets_pixel(px);
//NX:     }
//NX:   }
//Y:   leave_pixels(lane);
//NX:   end_group();
//NX: }
//X: @compute @workgroup_size(4, 4)
//X: fn sheets_tiled(@builtin(local_invocation_id) at: vec3u, @builtin(local_invocation_index) lane: u32, @builtin(workgroup_id) wg: vec3u, @builtin(num_workgroups) nw: vec3u) {
//X:   let wg_idx = wg.x + nw.x * wg.y;
//X:   begin_group(lane, wg_idx);
//X:   f_spill_tid = wg_idx * 16u + lane;
//X:   let total = atomicLoad(&left[9]) * 4u;
//X:   let step_tile = group_stride(4u, nw) - 3u;
//X:   var s = wg_idx * 4u;
//X:   while s < total {
//X:     let k = s >> 2u;
//X:     let sub = s & 3u;
//X:     if LEFT_AT + cam.width * cam.height + k < arrayLength(&left) {
//X:       let tile = atomicLoad(&left[arrayLength(&left) - 1u - k]);
//X:       let row = (tile >> 16u) * 8u + at.y * 2u + (sub >> 1u);
//X:       let px = vec2u((tile & 0xffffu) * 8u + at.x * 2u + (sub & 1u), round.y0 + row);
//X:       if px.x < cam.width && row < round.rows && px.y < cam.height {
//X:         sheets_pixel(px);
//X:       }
//X:     }
//X:     s += select(1u, step_tile, sub == 3u);
//X:   }
//X:   end_group();
//X: }
//K: // The pixels a paint-free `sheets_tiled` left (`//Y:`, web/src/shader_plan.ts),
//K: // 32 a group and packed tight: the rare clear bodies with paint (e.g. an
//K: // electronics housing's transmission field) would otherwise give every
//K: // unpainted clear panel the paint interpreter's registers and workgroup
//K: // memory. Its groups are planned by `plan_paint` (plan_sheets.wgsl).
//K: @compute @workgroup_size(32)
//K: fn sheets_paint(@builtin(local_invocation_index) lane: u32, @builtin(workgroup_id) wg: vec3u) {
//K:   let group = wg.x + 65535u * wg.y;
//K:   begin_group(lane, group);
//K:   let k = group * 32u + lane;
//K:   if k < atomicLoad(&left[PAINTED]) {
//K:     let i = atomicLoad(&left[left_at() + k]);
//K:     sheets_pixel(vec2u(i % cam.width, i / cam.width));
//K:   }
//K:   end_group();
//K: }
//XL: // The pixels a `sheets_tiled` without the formulas left (`//Y:`), 32 a group,
//XL: // two a thread, each body swept as those are till a box is marched and from
//XL: // there a face a walk (`//L:`). Where a box is marched here and there among a
//XL: // model's ghosts, every pixel of all of them would otherwise be walked face
//XL: // by face through `instance`, with the march's registers (an M4, a robot of 899
//XL: // parts: 316 ms a moving frame). Its groups are planned by `plan_paint`.
//XL: @compute @workgroup_size(4, 4)
//XL: fn sheets_left(@builtin(local_invocation_index) lane: u32,
//XL: //XS:   @builtin(num_workgroups) nw: vec3u,
//XL:   @builtin(workgroup_id) wg: vec3u) {
//XL:   let group = wg.x + 65535u * wg.y;
//XL:   begin_group(lane, group);
//XL:   f_spill_tid = group * 16u + lane;
//XL:   // What the ghosts' formulas may run is the picture's, shared among its pixels (a
//XL:   // row alone, a pick's, may run it all), and nothing where they are most of a
//XL:   // close-up (a printer's belts and wires took an M4 5.6 s): their boxes' film then.
//XL:   let n = max(atomicLoad(&left[PAINTED]), 1u);
//XL:   cross_film_most = select(select(min(1000000000u / n, 20000u), 20000u, round.rows <= 1u), 0u, n > left_most());
//XL:   if BOUNDED {
//XL:     cross_film_most = 0xffffffffu;
//XL:   }
//XL:   // (To the list's end, not to 2: a loop a driver could unroll is two copies of the march.)
//XL:   var end = min(atomicLoad(&left[PAINTED]), group * 32u + 32u);
//XL:   var k = group * 32u + lane;
//XL: //XS:   // (As few groups as the spill buffer has room for, each in turn: on by as many again.)
//XL: //XS:   end = atomicLoad(&left[PAINTED]);
//XL: //XS:   let on = group_stride(32u, nw) - 16u;
//XL:   while k < end {
//XL:     let i = atomicLoad(&left[left_at() + k]);
//XL:     sheets_pixel(vec2u(i % cam.width, i / cam.width));
//XL: //XS:     k += select(0u, on - 16u, (k & 31u) >= 16u);
//XL:     k += 16u;
//XL:   }
//XL:   end_group();
//XL: }
fn sheets_pixel(px: vec2u) {
  let i = px.y * cam.width + px.x;
  let g = gbuf[i];
  if (g.flags & 1u) == 0u || (g.flags & UNFINISHED) != 0u {
    return;
  }
  let d = pixel_dir(px);
  let behind = min(select(1e30, g.t, g.inst >= 0), floor_t(d));
  let out = sheets_trace(i, d, behind);
//Y:   if sheet_k != 0xffffffffu {
//Y:     return;
//Y:   }
  if ran_out() {
    gbuf[i].flags = g.flags | UNFINISHED;
    return;
  }
  // (Not where it stands for the pixels about it, which `fill` in veil_fill.wgsl asks.)
  if out.front_inst < 0 && !(FAST_F32 && ((round.spare.x >> 1u) & 3u) != 0u) {
    // (No face on the way: the pixel is as if its ray had crossed no clear
    // body's bounds, and its veil is left unwritten and unread.)
    gbuf[i].flags = g.flags & ~1u;
    return;
  }
  veil[i] = out;
}

// The faces kept, nearest first. A face: how far, its slope (two numbers:
// folded onto a square); what it lets through (its tint, 8 bits a colour; top
// byte 1 where the ray goes into the body there, 0 where it leaves) or, top
// byte 255, that it is a ghost's; a dull face's metal, roughness, how much it
// covers and whether the ray goes into the body there (`dull`); and which
// instance the face came from.
struct Faces {
  face: array<vec3f, SHEETS_KEEP>,
  lets: array<u32, SHEETS_KEEP>,
  dulls: array<u32, SHEETS_KEEP>,
  bodies: array<i32, SHEETS_KEEP>,
  n: u32,
}

// As far as a face is wanted: what is behind (the solid surface or the
// floor), the cut, and once SHEETS_KEEP faces are kept the farthest of them.
var<private> s_far: f32;
// The body being walked: where its walk goes on from (0: its start), which
// way its last face went (1 out of material, -1 into it, 0 none yet), and
// how many faces it has given.
var<private> s_along: f32;
var<private> s_way: i32;
var<private> s_faces: u32;
// The last face of it kept, how far (-3e38: none yet).
var<private> s_kept: f32;
// The clear walls in one layer: each body's front face alone, and the nearest
// two faces kept (`round.spare.x`'s ROUND_ONE_LAYER: the browser's `performance`
// quality, moving and at rest alike, so stopping changes no glass). Unset (the
// window never sets it), every layer, as ever.
fn one_layer() -> bool {
  return (round.spare.x & ROUND_ONE_LAYER) != 0u;
}

// A face of instance `inst` found `t` along `d`, its slope `nw` (out of
// material) and which way it goes: kept if it is new and among the nearest.
fn keep_face(f: ptr<function, Faces>, t: f32, nw: vec3f, inst: u32, way: i32, d: vec3f) {
  let same = 2e-3 + 2.0 * held(t);
  if abs(t - s_kept) < same || ((*f).n == SHEETS_KEEP && t >= (*f).face[SHEETS_KEEP - 1u].x) {
    return;
  }
  var through = 0xff000000u;
  var dull = 0u;
  if (irec_at(inst).x & GHOSTED) == 0u {
    let l = look_at(irec_at(inst).y);
    var base = l.base;
    var clear = l.clear;
    var metal = l.metal;
    var rough = l.rough;
//K:     // Paint a field gives (shapes.rs `changing_paint`: the look's
//K:     // eighth number k + 1): its colour and transmission where the
//K:     // ray crosses, paid for first as shade.wgsl pays for it.
//K:     _ = geo_word(0u);
//K:     let kp = bitcast<u32>(l.spare.y);
//K:     if kp != 0u {
//K:       let fp = face_point(inst, d, t);
//K:       let cost = changing_units(changing_paint_steps(kp - 1u, fp), 1u) + 8u;
//K:       while !spend(cost) && more_work() {
//K:       }
//K:       if ran_out() {
//K:         return;
//K:       }
//K:       let c = changing_paint(kp - 1u, fp);
//K:       base = select(base, linear(clamp(vec3f(c[0], c[1], c[2]), vec3f(0.0), vec3f(1.0))), vec3<bool>(c[0] > -1e29, c[1] > -1e29, c[2] > -1e29));
//K:       clear = select(clear, clamp(c[5], 0.0, 1.0), c[5] > -1e29);
//K:       metal = select(metal, clamp(c[3], 0.0, 1.0), c[3] > -1e29);
//K:       rough = select(rough, max(clamp(c[4], 0.0, 1.0), 0.08), c[4] > -1e29);
//K:     }
    // (`CLEAR_DULL` false: every clear body's look is clear enough to see
    // through, so no face is dull.)
    if !CLEAR_DULL || clear >= 0.3 {
      through = pack4x8unorm(vec4f(sqrt(vec3f(clear) + base * (1.0 - clear)), 0.0)) | select(0u, 1u << 24u, way == -1);
    } else {
      // A region the field leaves (nearly) opaque: a faceplate, a label,
      // an insert. Its colour kept as its square root (dark ones keep
      // their levels in 8 bits), top byte 2.
      through = pack4x8unorm(vec4f(sqrt(base), 0.0)) | (2u << 24u);
      dull = pack4x8unorm(vec4f(metal, rough, 1.0 - clear / 0.3, select(0.0, 1.0, way == -1)));
    }
  }
  // In its place among them: the farther ones a slot on, the farthest
  // dropped once all are kept.
  var j = min((*f).n, SHEETS_KEEP - 1u);
  for (; j > 0u && (*f).face[j - 1u].x > t; j--) {
    (*f).face[j] = (*f).face[j - 1u];
    (*f).lets[j] = (*f).lets[j - 1u];
    (*f).dulls[j] = (*f).dulls[j - 1u];
    (*f).bodies[j] = (*f).bodies[j - 1u];
  }
  (*f).face[j] = vec3f(t, fold(nw));
  (*f).lets[j] = through;
  (*f).dulls[j] = dull;
  (*f).bodies[j] = i32(inst) | select(0, i32(VEIL_EXIT), way == 1);
  (*f).n = min((*f).n + 1u, SHEETS_KEEP);
  s_kept = t;
  // (All kept: nothing as far as the farthest is wanted; in one layer, the second nearest.)
  if (*f).n == SHEETS_KEEP {
    s_far = min(s_far, (*f).face[SHEETS_KEEP - 1u].x);
  }
  if one_layer() && (*f).n >= 2u {
    s_far = min(s_far, (*f).face[1].x);
  }
}

// One box of instance `ii`, as shader.wgsl's `try_box` comes to it (its
// lines, to the sweep: clipped to where the body's walk goes on from), and
// every face the ray has in it, each as `solve_w0` would find it from where
// the last left off: its crossings are gone over once, in order, with that
// solver's rules (in material where the ray comes in; into material and
// still in it THIN on; out of material), and after a face those of the next
// 0.001 mm are passed and the material asked again there. True: the walk of
// this body ends here (out of work, `halt`; its faces all found; a box of a
// formula).
fn sheet_box(ii: u32, word: u32, bmin: vec3i, o1: vec3f, t0: f32, came_in: f32, dg: vec3f, inv: vec3f, d: vec3f, cut_at: f32, f: ptr<function, Faces>) -> bool {
  let I = &insts[ii];
  let bsz = vec3i(1 << ((word >> 28u) & 7u));
  var A = I.anchor.xyz;
  if I.la != 255u {
    let asz = i32(1u << (2u * I.la));
    A = vec3f((bmin & vec3i(~(asz - 1))) + vec3i(asz / 2));
  }
  var h0 = o1 - A;
  if !FAST_F32 {
    h0 = vec3f(rnd(o1.x - A.x), rnd(o1.y - A.y), rnd(o1.z - A.z)) + o1_lo;
  }
  let blo = vec3f(bmin) - A;
  let bhi = blo + vec3f(bsz);
  let ta = (blo - h0) * inv;
  let tb = (bhi - h0) * inv;
  let lo = min(ta, tb);
  let hi = max(ta, tb);
  var te = max(max(lo.x, lo.y), lo.z);
  let tf = min(min(hi.x, hi.y), hi.z);
  let clip = max(cut_at, s_along);
  let origin = vec3f(I.m0.w, I.m1.w, I.m2.w) + vec3f(dot(I.m0.xyz, pixel_origin), dot(I.m1.xyz, pixel_origin), dot(I.m2.xyz, pixel_origin));
  if !(tf >= max(te, clip - t0)) || t0 + te >= s_far {
    return false;
  }
  let forward = dg >= vec3f(0.0);
  let outside = te > clip - t0 || (t0 == came_in && came_in > 0.0 && clip <= came_in);
  te = max(te, clip - t0);
  var x = h0 + dg * te;
  if !FAST_F32 && max(max(abs(h0.x), abs(h0.y)), abs(h0.z)) + abs(te) * max(max(abs(dg.x), abs(dg.y)), abs(dg.z)) > NEAR {
    x = vec3f(
      along_ray(vec2f(o1.x, o1_lo.x), vec2f(dg.x, dg_lo.x), te, A.x),
      along_ray(vec2f(o1.y, o1_lo.y), vec2f(dg.y, dg_lo.y), te, A.y),
      along_ray(vec2f(o1.z, o1_lo.z), vec2f(dg.z, dg_lo.z), te, A.z));
  }
  x = clamp(x, blo, bhi);
  if outside {
    if lo.x >= lo.y && lo.x >= lo.z {
      x.x = select(bhi.x, blo.x, forward.x);
    } else if lo.y >= lo.z {
      x.y = select(bhi.y, blo.y, forward.y);
    } else {
      x.z = select(bhi.z, blo.z, forward.z);
    }
  }
  let tv = (select(blo, bhi, forward) - x) * inv;
  let span = max(min(min(tv.x, tv.y), tv.z), 0.0);
  let D = dg * span;
  thin = THIN / max(span, 1e-20);
  let prog = word & 0xfffffffu;
  let w0 = geo_word(prog);
  if (w0 & 0xffffu) == 512u {
//L:     // (One a formula marches: shader.wgsl `try_box`. The rest nothing draws.)
//L:     if (geo_word(prog + 1u) & 0x80000000u) != 0u {
//L:       if all_here() || ((FAST_F32 || sheet_film) && (irec_at(ii).x & GHOSTED) != 0u) {
//L:         return film_box(f, ii, max(t0 + te, clip), d);
//L:       }
//L:       if film_alone() {
//L:         return false;
//L:       }
//L:       if leave_box(t0 + te) {
//L:         return true;
//L:       }
//L:     }
    return false; // (a refused box where none marches it: passed)
  }
  // A box come into in material is a face into it while the ray is out of
  // this body's material (a face on a box's side is the box before's at its
  // end, or the next one's at its start, as rounding has it), and not once
  // it is in; nor where the ray was in material SEAM_NEAR before a way in
  // that is not through the body's bounds (shader.wgsl `seam_walls`: a box
  // beside one left out as wholly in material).
  let entered = outside && s_way != -1;
  var near = 1e30;
  if SEAM_WALLS {
    let k = select(select(2u, 1u, lo.y >= lo.z), 0u, lo.x >= lo.y && lo.x >= lo.z);
    let face = x[k] + A[k];
    if face != 0.0 && face != I.n[k] {
      near = max(SEAM_NEAR / max(span, 1e-20), 2.0 * WIN);
    }
  }
  // (The box's surfaces and its and/or tree: `solve_w0`'s.)
  n_atoms = w0 & 63u;
  tabled = (w0 & 256u) != 0u;
  if tabled && n_atoms <= 4u {
    table = w0 >> 16u;
    ops_at = 0u;
    ref0 = 0u;
    ref1 = 0u;
    if n_atoms >= 1u {
      ref0 = geo_word(prog + 1u);
    }
    if n_atoms == 2u {
      ref1 = geo_word(prog + 2u);
    }
  } else if (w0 & 1024u) != 0u {
    table = 0u;
    ops_at = geo_word(lay.ops + (w0 >> 16u));
    ref0 = geo_word(prog + 1u);
    ref1 = 0u;
  } else {
    table = geo_word(prog + 1u);
    ops_at = table;
    ref0 = geo_word(prog + 2u);
    ref1 = 0u;
    if n_atoms == 2u {
      ref1 = geo_word(prog + 3u);
    }
  }
  from_s = -1e30;
  from_q = 0u;
  seam_from = near;
  if !sweep(x, D) {
    return true;
  }
  var ng = ngs;
  var bits = negative(ng);
  // Establish the material and any wall on entry once. Only crossings
  // ahead of us (and the short step past a face) need the loop.
  var state = inside(bits);
  var wall = entered && state;
  if SEAM_WALLS && wall && near < 1e20 {
    wall = !inside(negative(ngs_before));
  }
  // (`solve_w0`'s: 0 in material where the ray comes in, 1 looking for a
  // crossing into material or out of it, 2 into material at c, looking for
  // the way out within THIN.)
  var phase = select(1u, 0u, wall);
  var c = 0.0;
  var first = 0u;
  var i = 0u;
  // Skip crossings close to a face just taken. Only the signs after
  // the last skipped crossing matter when the walk resumes.
  var resuming = false;
  var resume = 0.0;
  // (A crossing a turn, and two for each face.)
  for (var turn = 0u; turn < 320u; turn++) {
    // A face found this turn: where, its surface, whether the ray leaves material there.
    var hit = -1.0;
    var which_r = 0u;
    var out_of = false;
    if i >= e_n && e_more {
      // The four are used up and there are more: again, from the last.
      from_s = e_s.w;
      from_q = e_q.w;
      if !sweep(x, D) {
        return true;
      }
      i = 0u;
    }
    let have = i < e_n;
    let s = select(select(e_s.z, e_s.w, i >= 3u), select(e_s.x, e_s.y, i == 1u), i < 2u);
    let q = select(select(e_q.z, e_q.w, i >= 3u), select(e_q.x, e_q.y, i == 1u), i < 2u);
    if resuming {
      if have && s <= resume {
        i++;
        ng = turned(ng, (q >> 3u) | (((q >> 1u) & 3u) << 5u));
        continue;
      }
      phase = 1u;
      resuming = false;
      let nb = negative(ng);
      if nb != bits {
        bits = nb;
        state = inside(bits);
      }
      continue;
    } else if phase == 2u && !(have && s - c < thin) {
      // No way out within THIN: a wall.
      if c >= 1.0 + WIN {
        return false; // past this box: the next one's to report
      }
      hit = c;
      which_r = surface(first >> 3u);
    } else if phase == 0u && !(have && s < thin) {
      // In material where the ray comes in, and still in it THIN on.
      hit = 0.0;
      which_r = surface(nearest);
    } else if !have {
      return false;
    } else {
      // The crossing turns its part's sign.
      i++;
      ng = turned(ng, (q >> 3u) | (((q >> 1u) & 3u) << 5u));
      let nb = negative(ng);
      if nb == bits {
        continue;
      }
      bits = nb;
    }
    if hit < 0.0 {
      let now = inside(bits);
      if phase == 0u {
        if !now { // the material ended within THIN of the way in: passed
          state = false;
          phase = 1u;
        }
        continue;
      }
      if phase == 2u {
        if !now { // out again within THIN: a sheet, passed
          phase = 1u;
        }
        continue;
      }
      if now == state {
        continue;
      }
      if !state {
        c = s;
        first = q;
        phase = 2u;
        continue;
      }
      // The ray was in material: the way out.
      hit = s;
      which_r = surface(q >> 3u);
      out_of = true;
    }
    // A face, `hit` of the way across the box: past it the ray is in
    // material, or out of it.
    state = !out_of;
    let t = t0 + te + hit * span;
    if t >= s_far {
      return true;
    }
    s_faces++;
    if t < cut_at {
      s_along = max(s_along, cut_at) + 1e-3 + held(cut_at);
    } else if out_of || s_way != -1 {
      // (The normal is the field's slope: it points out of material. An
      // into-material crossing always gives way -1, so skip it when already
      // in material without reading the surface slope.)
      let g = slope_of(which_r, x + D * hit);
      var nw = I.m0.xyz * g.x + I.m1.xyz * g.y + I.m2.xyz * g.z;
      let len = length(nw);
      if len > 0.0 {
        nw = nw / len;
        if (dot(nw, d) > 0.0) != out_of {
          nw = -nw;
        }
      } else {
        nw = -normalize(d);
      }
      let way = select(-1, 1, dot(nw, d) > 0.0);
      if way != s_way {
        s_way = way;
        keep_face(f, t, nw, ii, way, d);
        if halt != 0u {
          return true;
        }
      }
      s_along = t + 1e-3 + held(t);
    } else {
      s_along = t + 1e-3 + held(t);
    }
    if s_faces >= select(SHEETS_FACES, 1u, one_layer()) {
      return true;
    }
    // With no more crossings this box has no further faces.
    if i >= e_n && !e_more {
      return false;
    }
    resume = (s_along - (t0 + te)) / max(span, 1e-20);
    if resume > 1.0 {
      return false;
    }
    resuming = true;
  }
  return false;
}

// Instance `ii`'s faces from where its walk goes on from (`s_along`; none
// before `cut_at`, the cut) as far as `s_far`: its tree of 4 x 4 x 4 blocks
// stepped through once, front to back (shader.wgsl `instance`'s walk, a body
// followed whole), each box of it given to `sheet_box`. Out of work (`halt`),
// it is walked again from `s_along` once given more.
fn sheet_walk(ii: u32, d: vec3f, cut_at: f32, f: ptr<function, Faces>) {
  let I = &insts[ii];
  let clip = max(cut_at, s_along);
  let origin = vec3f(I.m0.w, I.m1.w, I.m2.w) + vec3f(dot(I.m0.xyz, pixel_origin), dot(I.m1.xyz, pixel_origin), dot(I.m2.xyz, pixel_origin));
  // The ray in the body's grid units, direction and eye: as pairs at rest,
  // in singles alone in a moving picture's (`FAST_F32`).
  var dg: vec3f;
  var og: vec3f;
  var dx: vec2f;
  var dy: vec2f;
  var dz: vec2f;
  var og_lo: vec3f;
  if FAST_F32 {
    dg = vec3f(dot(I.m0.xyz, d), dot(I.m1.xyz, d), dot(I.m2.xyz, d));
    og = origin;
  } else {
    // First the bounds in singles, padded past anything their rounding
    // could move them: a ray they miss, the pairs below miss too.
    let dg_f = vec3f(dot(I.m0.xyz, d), dot(I.m1.xyz, d), dot(I.m2.xyz, d));
    let og_f = origin;
    let m_l1 = vec3f(dot(abs(I.m0.xyz), vec3f(1.0)), dot(abs(I.m1.xyz), vec3f(1.0)), dot(abs(I.m2.xyz), vec3f(1.0)));
    let pad_base = vec3f(1e-4) * (abs(og_f) + I.n.xyz + vec3f(1.0));
    let np = abs(dg_f) > 1e-4 * m_l1;
    let inv_f = select(vec3f(1.0), vec3f(1.0) / dg_f, np);
    let ta_f = (-pad_base - og_f) * inv_f;
    let tb_f = (I.n.xyz + pad_base - og_f) * inv_f;
    let lo_f = select(vec3f(-1e30), min(ta_f, tb_f), np);
    let hi_f = select(vec3f(1e30), max(ta_f, tb_f), np);
    let t0_f = max(max(max(max(lo_f.x, lo_f.y), lo_f.z), 0.0), clip) * 0.999;
    let t1_f = min(min(hi_f.x, hi_f.y), hi_f.z) * 1.001;
    if !(t1_f > t0_f) || t0_f >= s_far {
      return;
    }
    let t_bound = max(min(t1_f, s_far), 0.0);
    let pad_p = pad_base + 2e-4 * m_l1 * t_bound;
    if any(!np & ((og_f < -pad_p) | (og_f > I.n.xyz + pad_p))) {
      return;
    }
    zero = bitcast<u32>(I.anchor.w);
    let dir = map_ray(ii, d);
    dx = dir[0];
    dy = dir[1];
    dz = dir[2];
    dg = vec3f(dx.x, dy.x, dz.x);
    dg_lo = vec3f(dx.y, dy.y, dz.y);
    let delta = map_ray(ii, pixel_origin);
    let ex = pair_add(vec2f(I.m0.w, I.s0.w), delta[0]);
    let ey = pair_add(vec2f(I.m1.w, I.s1.w), delta[1]);
    let ez = pair_add(vec2f(I.m2.w, I.s2.w), delta[2]);
    og = vec3f(ex.x, ey.x, ez.x);
    og_lo = vec3f(ex.y, ey.y, ez.y);
  }
  let inv = safe_inv(dg);
  let ta = -og * inv;
  let tb = (I.n.xyz - og) * inv;
  let lo = min(ta, tb);
  let hi = max(ta, tb);
  let came_in = max(max(max(lo.x, lo.y), lo.z), 0.0);
  let t0 = max(came_in, clip);
  let t1 = min(min(hi.x, hi.y), hi.z);
  if !(t1 * 1.000001 > t0) || t0 >= s_far {
    return;
  }
  // The point the walk starts from: t0 along the ray, to its last digit.
  var o1: vec3f;
  if FAST_F32 {
    o1 = og + dg * t0;
  } else {
    let px = pair_add(vec2f(og.x, og_lo.x), pair_times(dx, t0));
    let py = pair_add(vec2f(og.y, og_lo.y), pair_times(dy, t0));
    let pz = pair_add(vec2f(og.z, og_lo.z), pair_times(dz, t0));
    o1 = vec3f(px.x, py.x, pz.x);
    o1_lo = vec3f(px.y, py.y, pz.y);
  }
  let forward = dg >= vec3f(0.0);
  let top = vec3i(I.n.xyz);
  var lvl = I.depth - 1u;
  var ns: array<u32, BRICK_DEPTH>;
  var cur_word = I.root;
  var cur_mlo = tree_at(cur_word & 0x3fffffffu);
  var cur_mhi = tree_at((cur_word & 0x3fffffffu) + 1u);
  var t = 0.0;
  var c = clamp(vec3i(floor(o1)), vec3i(0), top - 1) & vec3i(~((1 << (2u * lvl)) - 1));
  // Like instance(), gather occupied slots, then leaves. A zero size
  // starts a block without advancing.
  var guard = 0u;
  var bmin = vec3i(0);
  var bsz = vec3i(0);
  loop {
    var kid: u32;
    loop {
      var bit: u32;
      loop {
        if bsz.x != 0 {
          let sh = 2u * lvl;
          // On to whatever lies past this box or empty slot.
          let far = vec3f(bmin) + select(vec3f(0.0), vec3f(bsz), forward);
          let tv = (far - o1) * inv;
          let face = brick_exit(tv, c, bmin + select(vec3i(-1), bsz, forward), top);
          let te = face.t;
          if t0 + te >= s_far || te >= t1 - t0 {
            return;
          }
          t = max(t, te);
          if u32(face.next) >= u32(face.limit) {
            return;
          }
          // As in instance(), climb only if a bit above the slot changed.
          if (face.changed >> (sh + 2u)) != 0u {
            lvl = firstLeadingBit(face.changed) >> 1u;
            if STACK_SHARED {
              cur_word = brick_nodes[lvl * GROUP_SIZE + f_lane];
            } else {
              cur_word = ns[lvl];
            }
            let next_node = cur_word & 0x3fffffffu;
            cur_mlo = tree_at(next_node);
            cur_mhi = tree_at(next_node + 1u);
          }
          if bsz.x != (1 << sh) {
            // A box wider than a slot: the ray may leave it from another
            // slot than the one it was found in.
            c = clamp(vec3i(floor(o1 + dg * t)), bmin, bmin + bsz - 1);
          }
          c = select(c, vec3i(face.next), face.axis);
          c = c & vec3i(~((1 << (2u * lvl)) - 1));
        }
        if guard >= MAXSTEPS {
          return;
        }
        guard++;
        if !spend(1u) {
          return; // out of work: walked again with more
        }
        let sh = 2u * lvl;
        let s = (vec3u(c) >> vec3u(sh)) & vec3u(3u);
        bit = s.x | (s.y << 2u) | (s.z << 4u);
        let held = (((select(cur_mhi, cur_mlo, bit < 32u)) >> (bit & 31u)) & 1u) != 0u;
        bmin = c;
        bsz = vec3i(1 << sh);
        if held {
          break;
        }
      }
      kid = brick_child(cur_word, cur_mlo, cur_mhi, bit);
      if (kid & 0x80000000u) == 0u {
        break;
      }
      // A smaller block: go in where the ray now is.
      if STACK_SHARED {
        brick_nodes[lvl * GROUP_SIZE + f_lane] = cur_word;
      } else {
        ns[lvl] = cur_word;
      }
      lvl -= 1u;
      cur_word = kid & 0x7fffffffu;
      let next_node = cur_word & 0x3fffffffu;
      cur_mlo = tree_at(next_node);
      cur_mhi = tree_at(next_node + 1u);
      let p = vec3i(floor(o1 + dg * t));
      c = clamp(p, c, c + bsz - 1) & vec3i(~((1 << (2u * lvl)) - 1));
      bsz = vec3i(0);
    }
    bsz = vec3i(1 << ((kid >> 28u) & 7u));
    bmin = c & ~(bsz - vec3i(1));
    if sheet_box(ii, kid, bmin, o1, t0, came_in, dg, inv, d, cut_at, f) {
      return;
    }
  }
}

fn sheets_trace(i: u32, d: vec3f, behind: f32) -> Veil {
  // As far as what is behind: the solid surface or the floor.
  s_far = 1e20;
  if behind < 1e30 {
    s_far = behind + 2e-3 + held(behind);
  }
  // (Cut: the faces in the half kept, none on the cut itself.)
  let kept = slice_span(pixel_origin, d);
  s_far = min(s_far, kept.y);
  var out = Veil(vec3f(0.0), 1e30, vec3f(1.0), -1);
  if kept.x >= s_far {
    return out;
  }
  begin_work();
//XL:   cross_spent = u32(cross_film_most == 0u);
//Y:   sheet_film = film_alone() || atomicLoad(&left[PAINTED]) > left_most();
  var faces: Faces;
  seam_walls = true;
  ray_from = pixel_origin;
  // (Where a march of a part drawn from its formula was left unsure, or
  // passed a band, nearest along the ray of every body's: `//X:`.)
  unsure_from = 1e30;
  band_from = 1e30;
  defer_from = 1e30;
  var w: Leaves;
  leaves_from(&w, lit.clear, d);
  // (Past its budget the walk asks for more in one place, and the body it
  // stopped in is walked on from its last face: common.wgsl `walk_scene`.)
  var redo = -1;
  loop {
    if halt != 0u && !more_work() {
      break;
    }
    var ii = redo;
    redo = -1;
    if ii < 0 {
      ii = next_leaf(&w, cam.eye.xyz + pixel_origin, kept.x, s_far, 0.0);
      if ii == -2 {
        continue;
      }
      if ii < 0 {
        break;
      }
//Y:       // Painted clear body: leave this pixel to `sheets_paint` (preserving gbuf[i].flags).
//Y:       let ir = irec_at(u32(ii));
//Y:       if !film_alone() && !all_here() && (ir.x & GHOSTED) == 0u && bitcast<u32>(look_at(ir.y).spare.y) != 0u {
//Y:         sheet_k = atomicAdd(&wg_sheet_n, 1u);
//Y:         sheet_px = i;
//Y:         return out;
//Y:       }
      s_along = 0.0;
      s_way = 0;
      s_faces = 0u;
      s_kept = -3e38;
    }
//NX:     sheet_walk(u32(ii), d, kept.x, &faces);
//Y:     if sheet_marches {
//Y:       sheet_k = atomicAdd(&wg_sheet_n, 1u);
//Y:       sheet_px = i;
//Y:       return out;
//Y:     }
//XL:     sheet_marches = false;
//XL:     sheet_film = cross_spent > cross_film_most;
//XL:     sheet_walk(u32(ii), d, kept.x, &faces);
//XL:     if !sheet_marches {
//XL:       if halt != 0u {
//XL:         redo = ii;
//XL:       }
//XL:       continue;
//XL:     }
//XL:     // (A ghost is a faint film: its crossings are wanted to a part of a pixel, not to 0.1 µm.
//XL:     // Never 0, the eye in its first box: that is a body whose march has no bound. The window's
//XL:     // are marched as a clear wall's are: only a picture at rest marches them.)
//XL:     cross_film = select(0.0, max(0.2 * cam.scale / f32(cam.height) * select(sheet_marches_from, cam.eye.w, cam.eye.w > 0.0), 1e-3), !BOUNDED && (irec_at(u32(ii)).x & GHOSTED) != 0u);
//X:     // Formula-marching clear walls walk every face through `instance` alone (fitted and
//X:     // formula boxes alike), avoiding compiling both `sheet_walk` and `instance` in one shader.
//X:     for (; s_faces < select(SHEETS_FACES, 1u, one_layer()); s_faces++) {
//X:       // (A box come into in material is a face into it while the ray is
//X:       // out of this body's material, and not once it is in.)
//X:       seam = s_way != -1;
//X:       clip_t = max(kept.x, s_along);
//X:       best = s_far;
//X:       res = no_hit();
//X:       instance(u32(ii), d);
//X:       changing_normal(d);
//X:       if halt != 0u || res.cell < 0 {
//X:         break;
//X:       }
//X:       let t = res.t;
//X:       if t < kept.x {
//X:         s_along = max(s_along, kept.x) + 1e-3 + held(kept.x);
//X:         continue;
//X:       }
//X:       // (The normal is the field's slope: it points out of material.)
//X:       let nw = vec3f(res.nx, res.ny, res.nz);
//X:       let way = select(-1, 1, dot(nw, d) > 0.0);
//X:       if way != s_way {
//X:         s_way = way;
//X:         keep_face(&faces, t, nw, u32(ii), way, d);
//X:         if halt != 0u {
//X:           break;
//X:         }
//X:       }
//X:       s_along = t + 1e-3 + held(t);
//X:     }
//XL:     if cross_film > 0.0 && cross_spent > cross_film_most && s_faces < select(SHEETS_FACES, 1u, one_layer()) {
//XL:       _ = film_box(&faces, u32(ii), max(sheet_marches_from, s_along), d);
//XL:     }
    if halt != 0u {
      redo = ii;
    }
  }
  if defer_from < 1e30 && !ran_out() {
    halt = DEFER;
  }
  end_work(i);
  if ran_out() {
    return out;
  }
  // Nearest first.
  for (var k = 0u; k < faces.n; k++) {
    if k >= 2u && one_layer() {
      break;
    }
    let t = faces.face[k].x;
    let n2 = faces.face[k].yz;
    let through = faces.lets[k];
    let dull = faces.dulls[k];
    let body_raw = faces.bodies[k];
    let body = body_raw & ~i32(VEIL_EXIT);
    if k == 0u {
      band_unsure(t, false);
      out.front_t = t;
      out.front_inst = body_raw | select(0, i32(UNSURE_HIT), unsure_from <= t);
    }
    if lay_face(&out, d, n2, through, dull, body) {
      break;
    }
  }
  return out;
}

// A kept face laid over the veil so far, the nearer ones': the light it
// sends to the eye, and its tint on what is behind. True: nothing behind
// it shows.
fn lay_face(out: ptr<function, Veil>, d: vec3f, n2: vec2f, through: u32, dull: u32, body: i32) -> bool {
  let v = -d;
  var nw = unfold(n2);
  if dot(nw, d) > 0.0 {
    nw = -nw;
  }
  let tag = through >> 24u;
  if tag == 255u {
    // A ghost's film: more of it where the face turns away.
    let facing = max(dot(nw, v), 0.0);
    let edge = (1.0 - facing) * (1.0 - facing);
    let a = FACING + (EDGE - FACING) * edge;
    (*out).glare += (*out).tint * FILM * (0.85 + 0.15 * facing) * a;
    (*out).tint *= 1.0 - a;
  } else if CLEAR_DULL && tag == 2u {
    // A dull face: lit as a solid surface is (shade.wgsl, without the
    // lamp's shadow, which the lamp pass's solid bodies alone cast), over
    // what is behind as much as it covers; all of it, and nothing behind shows.
    let c = unpack4x8unorm(through).xyz;
    let base = c * c;
    let mr = unpack4x8unorm(dull);
    var shown = dull_face(base, mr.x, max(mr.y, 0.08), nw, v);
    let finish = u32(bitcast<f32>(tables[(lay.looks >> 2u) + 2u * irec_at(u32(body)).y + 1u].z));
    if mr.w > 0.5 && finish >= 4096u {
      shown += base * glow_of(finish);
    }
    (*out).glare += (*out).tint * shown * mr.z;
    if mr.z >= 0.99 {
      (*out).tint = vec3f(0.0);
      return true;
    }
    let clear = 0.3 * (1.0 - mr.z);
    let f = 0.04 + 0.96 * pow5(1.0 - max(dot(nw, v), 0.0));
    (*out).tint *= (1.0 - mr.z) * sqrt(vec3f(clear) + base * (1.0 - clear)) * (1.0 - f);
  } else {
    let f = 0.04 + 0.96 * pow5(1.0 - max(dot(nw, v), 0.0));
    (*out).glare += (*out).tint * sky(nw * (2.0 * dot(nw, v)) - v) * f;
    if tag == 1u {
      // Its own light, where the ray goes in: its look's colour (a
      // paint's would want one more number kept a face).
      let lk = irec_at(u32(body)).y;
      let finish = u32(bitcast<f32>(tables[(lay.looks >> 2u) + 2u * lk + 1u].z));
      if finish >= 4096u {
        (*out).glare += (*out).tint * look_at(lk).base * glow_of(finish);
      }
    }
    (*out).tint *= unpack4x8unorm(through).xyz * (1.0 - f);
  }
  return false;
}

const PI: f32 = 3.14159265;
const WARM: vec3f = vec3f(1.0, 0.95, 0.86);
// A dull face's light towards the eye along `v`: shade.wgsl's lamp (GGX,
// Smith, Schlick), its sky's matte part, and its mirror of the sky by
// Karis's fit (`sheen`).
fn dull_face(base: vec3f, metal: f32, rough: f32, n: vec3f, v: vec3f) -> vec3f {
  let f0 = vec3f(0.04) * (1.0 - metal) + base * metal;
  let nv = max(dot(n, v), 1e-4);
  let l = lit.sun.xyz;
  let nl = dot(n, l);
  var c = vec3f(0.0);
  if nl > 0.0 {
    let vl = v + l;
    let hh = dot(vl, vl);
    if hh > 1e-8 {
      let nl_s = max(nl, 1e-4);
      let h = vl * inverseSqrt(hh);
      let nh = max(dot(n, h), 0.0);
      let a2 = rough * rough * rough * rough;
      let q = nh * nh * (a2 - 1.0) + 1.0;
      let D = a2 / (PI * q * q);
      let Gs = 0.5 / (nl_s * sqrt(a2 + (1.0 - a2) * nv * nv) + nv * sqrt(a2 + (1.0 - a2) * nl_s * nl_s));
      let F = f0 + (vec3f(1.0) - f0) * pow5(1.0 - max(dot(v, h), 0.0));
      c = (base * ((1.0 - metal) / PI) * (vec3f(1.0) - F) + F * (D * Gs)) * (nl * lit.sun.w) * WARM;
    }
  }
  let k = 0.5 + 0.5 * n.z;
  let e = sky(vec3f(0.0, 0.0, -1.0)) * PI * (1.0 - k) + lit.sky_e.xyz * k;
  let c0 = 1.0 - rough;
  let a004 = min(c0 * c0, exp2(-9.28 * nv)) * c0 + (-0.0275 * rough + 0.0425);
  let ab = vec2f(-1.04 * a004 + (-0.572 * rough + 1.04), 1.04 * a004 + (0.022 * rough - 0.04));
  let sheen = f0 * ab.x + vec3f(ab.y);
  return c + base * e * ((1.0 - metal) / PI) * (1.0 - (0.04 * ab.x + ab.y)) + sky(n * (2.0 * nv) - v) * max(sheen, vec3f(0.0));
}
