// The lit frame: what every pass of it shares. src/bin/lit.rs puts this
// after shader.wgsl (the boxes, their solver and the walk through a body,
// used as they are; that file's own `main` is cut off) and before one
// pass's own file. The frame is `one`'s sharp frame (the C++ look's light.h, in git, with
// flags mcwsg): each part's own look, clear walls, the lamp's shadow, a
// floor, the same sky and tone curve.
//
// A ray is always the same question, "what is the first surface from
// here", asked of the same boxes. What differs between the passes is who
// asks: every pixel (eye), the pixels whose ray crossed a clear or ghosted
// body's bounds (sheets), and every pixel again for its lamp ray and its
// colour (shade). Boxes marched with a formula are the formula pass's
// (formula_walk.wgsl).
//

struct Lit {
  sun: vec4f,     // towards the lamp; w: its light on a surface facing it
  sky_e: vec4f,   // the sky's light on level ground; w: the floor's height
  centre: vec4f,  // the scene's centre; w: how far out the floor has faded away
  exposure: f32,
  eps: f32,       // how far a lamp ray starts off its surface, mm
  flags: u32,     // `one`'s: LOOKS 1, SHADOW 2, GROUND 4, QUICK 256, CLEAR 512 (clear walls and ghosts)
  row: u32,       // pixels in a row of the list's dispatch
  solid: u32,     // where the tree of the solid bodies' bounds starts in `tlas` (NONE: there are none)
  clear: u32,     // and the clear and ghosted bodies' (the sheets pass's)
  sample: u32,    // a sum of pictures (shade.wgsl): 0 none, 1 the first, k the k-th
  spare: u32,
  slice: vec4f,   // the cut: xyz the unit normal of the half kept, w the eye's height over it (0: no cut)
}
// What a pixel's ray found: the first solid surface.
struct G {
  t: f32,
  nx: f32,
  ny: f32,
  nz: f32,
  inst: i32,   // -1: nothing
  look: u32,   // which of `looks` (UNFINISHED: `F_WAITS`)
  flags: u32,  // 1: the ray crossed a clear or ghosted body's bounds; UNFINISHED; UNSURE
  sun: u32,    // bits 0..7: lamp visibility, 8..15: short-range AO, 16..31: blocker inst + 1
}
// A look as ink holds it, colour already linear.
struct Look {
  base: vec3f,
  metal: f32,
  rough: f32,
  clear: f32,
  spare: vec2f,
}
// The light a look gives of itself, its colour's times: bits 12..24 of its
// seventh number (`spare.x`, looks.rs `Finish`), in 64ths.
fn glow_of(finish: u32) -> f32 {
  return f32(finish >> 12u) * (1.0 / 64.0);
}
// What the clear walls and ghosts in front of a pixel do to it: the light
// they send towards the eye, how they tint what is behind, and the nearest
// one (a clear wall's or a ghost's: what a pick takes where nothing solid is
// behind).
struct Veil {
  glare: vec3f,
  front_t: f32,
  tint: vec3f,
  front_inst: i32, // -1: no face. Bit 30: the nearest face is unsure. Bit 29: the nearest face leaves material.
}
const VEIL_EXIT: u32 = 0x20000000u;

const SHADOW: u32 = 2u;
const GROUND: u32 = 4u;
const CLEAR: u32 = 512u;
// The sun buffer's low byte holds the lamp result, the next byte holds
// short-range occlusion (ao.wgsl), and the upper 16 bits hold the previous
// shadow blocker instance + 1 (0 = none) for moving-frame reuse (lamp.wgsl).
const LAMP_MASK: u32 = 255u;
const AO_SHIFT: u32 = 8u;
const BLOCKER_SHIFT: u32 = 16u;
const BLOCKER_MAX: u32 = 65535u;

@group(0) @binding(20) var<uniform> lit: Lit;
@group(0) @binding(21) var<storage, read_write> gbuf: array<G>;
// Per placed body (packed in `tables` at `lay.irec`): x bit 0: clear, bit 1: ghosted; y: its look.
// Looks packed in `tables` at `lay.looks`.
const GHOSTED: u32 = 2u;

fn irec_at(i: u32) -> vec4u {
  return tables[(lay.irec >> 2u) + i];
}
fn look_at(i: u32) -> Look {
  let b = (lay.looks >> 2u) + 2u * i;
  let p = tables[b];
  let q = tables[b + 1u];
  return Look(bitcast<vec3f>(p.xyz), bitcast<f32>(p.w), bitcast<f32>(q.x), bitcast<f32>(q.y), bitcast<vec2f>(q.zw));
}

// Which pixels a submission draws, and the work each may do (README,
// "Bounded submissions"): a band of rows (`listed` 0: rows y0 to y0 + rows),
// or `listed` pixels of `todo` from y0 (pixels the round before left).
//
// Every unit of work a submission's rays do is paid for, before it is
// done, out of the submission's `pool`: a pass's group of 64 pixels takes
// `first` units for each of them when it begins (one ask of the pool for
// the group), a ray that would pass its own climbs a ladder (`more`, 0:
// none) a step at a time while the pool lasts, and what the group's rays
// were given and did not use is given back when the last of them is done
// (one more). Refused, the pixel is marked (G.flags UNFINISHED: later
// passes leave it) and put on `left` for the next round; past the ladder's
// top it is marked and counted, not drawn. The formula pass's marches are
// paid for out of the same pool (formula_march.wgsl `changing_pay`), and the
// paint by its formula's steps (shade.wgsl). So a submission's work is at most the pool and the little
// a pixel does uncounted (draw.rs `Model::draw`, lit/mod.rs `Ladder::most`),
// whatever the rays. Unbounded (`first` all ones) for a program that does
// not bound its submissions.
struct Round {
  y0: u32,
  rows: u32,
  listed: u32,
  first: u32,
  more: vec4u,
  pool: u32,
  shares: u32,  // the pool in this many shares
  spare: vec2u,
}
// `spare.x`: the formula walk's parity (bit 0), native-only shade flags
// (`ROUND_GBUF_READY`, `ROUND_DEFER_SHADE`), and the browser's switches
// (web/src/layout.ts `ROUND_*`; never set by the window): a moving picture's eye's
// crossings closed coarser (cross_sampling.wgsl `cross_fast`), and, moving
// and at rest alike, the clear walls in one layer (sheets.wgsl `one_layer`).
// `spare.y`: LOD.
// (A picture's ghosts drawn without their formulas, lit/sheets.wgsl `film_box`: a browser's slow one, and the window's till
// the shaders that march them are made.)
// (Bits 1 to 6: a moving picture's clear walls and ghosts traced a pixel in each block of 1, 2 or 4 pixels a side, its
// logarithm in two bits, then which pixel, two for x and two for y: sheets.wgsl `sheets_tiled`, veil_fill.wgsl.)
// (A browser's first picture, before the passes that draw what a clear part's own paint and formulas give are made:
// lit/sheets.wgsl `all_here`.)
const ROUND_ALL_HERE: u32 = 0x04000000u;
const ROUND_FILM: u32 = 0x08000000u;
const ROUND_GBUF_READY: u32 = 0x10000000u;
const ROUND_DEFER_SHADE: u32 = 0x20000000u;
const ROUND_FAST_CROSS: u32 = 0x40000000u;
const ROUND_ONE_LAYER: u32 = 0x80000000u;
@group(0) @binding(40) var<uniform> round: Round;
@group(0) @binding(41) var<storage, read> todo: array<u32>;
// [0]: pixels left for the next round; [1]: the most work one ray did;
// [2]: the work done, in sixteens; [3]: pixels not drawn (past the
// ladder's top); [4]: shade deferred (1 when ROUND_DEFER_SHADE skipped shade); [5..9): steps given, a step of
// the ladder each; [9]: the tiles the eye's pass listed for the clear walls'
// (eye.wgsl, down from the end of the buffer); [10]: groups the pool refused (counted
// where asked, but [0] and [3]); [11]: pixels whose eye's ray has an
// unsure answer, [12]: lamp rays taken as stopped on an unsure answer
// (shapes.rs `changing_cross`); [13] pixels left to the next round not for
// want of work (shader.wgsl DEFER, the formula pass's `leave_for_later`, of
// those in [0]); [14] pieces of boxes the formula pass's quick march left to
// its proving march; [15]: painted pixels a shade without paint left to
// `shade_paint` (shade.wgsl `//Y:`, a browser's alone: from [80], as its
// `left` holds no pixel for a later round); [16..80): the pool given out, in 64
// shares (a group draws on the share its number hashes to: a million rays
// adding to one word wait for each other); then from [80] the pixels left.
@group(0) @binding(42) var<storage, read_write> left: array<atomic<u32>>;
// A measurement (frame.rs `counting`, src/bin/profile): a pass's rays and
// their work added up at `b` (0 the eye's, 16 the clear walls', 32 the
// lamp's): rays, steps through trees, boxes solved, bodies entered, (none),
// solves of 2 to 4 surfaces and of 5 or more, rays that ran out of work,
// and the most steps and solves one invocation took.
const UNFINISHED: u32 = 4u;
const UNSURE: u32 = 8u;   // (a G's flag: its hit is an unsure answer: shapes.rs `changing_cross`)
const SHARES: u32 = 64u;
const LEFT_AT: u32 = 16u + SHARES;
const PAINTED: u32 = 15u;
var<private> spent_before: u32;  // (counted work: where this ray's began)
// The group's: the share of the pool it draws on, whether its rays' first
// units were given, what its rays give back, and how many are done.
var<workgroup> g_share: u32;
var<workgroup> g_given: u32;
var<workgroup> g_back: atomic<u32>;
var<workgroup> g_done: atomic<u32>;
var<private> began: bool;

// `n` units from the group's share of the pool, or false and nothing taken.
fn take(n: u32) -> bool {
  let at = g_share;
  if atomicAdd(&left[at], n) + n > round.pool / max(round.shares, 1u) {
    atomicSub(&left[at], n);
    return false;
  }
  return true;
}

// A pass's group begins, every thread of it before any leaves: one of them
// asks the pool for every thread's first units.
var<private> f_spill_tid: u32 = 0u;
fn begin_group(index: u32, group: u32) {
  f_lane = index;
  if !BOUNDED {
    return;
  }
  if index == 0u {
    g_share = 16u + ((group * 2654435761u) >> 26u) % max(round.shares, 1u);
    g_given = u32(round.first == 0xffffffffu || take(GROUP_SIZE * round.first));
    atomicStore(&g_back, 0u);
    atomicStore(&g_done, 0u);
    if g_given == 0u && lit.spare != 0u {
      atomicAdd(&left[10], 1u);
    }
  }
  workgroupBarrier();
  began = false;
}

// A thread of the group done, every one of them once: what it was given
// and did not use (all its first units, where it did no counted work) is
// added up, and the last thread done gives the group's back to the pool.
// (No barrier: threads done early leave the GPU to others.)
fn end_group() {
  if !BOUNDED {
    return;
  }
  var back = select(0u, round.first, g_given != 0u);
  if began {
    back = select(0u, budget - spent, budget >= spent);
  }
  atomicAdd(&g_back, back);
  if atomicAdd(&g_done, 1u) == GROUP_SIZE - 1u && round.first != 0xffffffffu {
    let all = atomicLoad(&g_back);
    if all > 0u {
      atomicSub(&left[g_share], all);
    }
  }
}

// The pixel thread `gid` draws this round, or none (x beyond the picture).
// A list's 64 a group are taken in turn: neighbours in the list are
// neighbours on the screen, mostly.
fn pixel_of(gid: vec3u) -> vec2u {
  if !BOUNDED || round.listed == 0u {
    let y = gid.y + round.y0;
    if gid.x >= cam.width || gid.y >= round.rows || y >= cam.height {
      return vec2u(0xffffffffu, 0u);
    }
    return vec2u(gid.x, y);
  }
  let k = (gid.x >> 3u) * 64u + gid.y * 8u + (gid.x & 7u);
  if k >= round.listed {
    return vec2u(0xffffffffu, 0u);
  }
  // (Bit 31: what a pixel carries to this round: lit/formula_walk.wgsl.)
  let p = todo[round.y0 + k] & 0x7fffffffu;
  return vec2u(p % cam.width, p / cam.width);
}

// The most a pixel's rays may do on step `t` of the ladder.
fn budget_at(t: u32) -> u32 {
  if t == 0u {
    return round.first;
  }
  return round.more[t - 1u];
}

// A ray's work in this pass begun: nothing done, its first units to do,
// if its group was given them (else it asks for them, at its first step).
fn begin_work() {
  halt = 0u;
  if !BOUNDED {
    return;
  }
  if began && round.first != 0xffffffffu {
    let rem = select(0u, budget - spent, budget >= spent);
    if rem > 0u {
      atomicAdd(&g_back, rem);
    }
  }
  spent = 0u;
  tier = 0u;
  spent_before = 0u;
  budget = select(select(0u, round.first, !began && g_given != 0u), 0xffffffffu, round.first == 0xffffffffu);
  began = true;
}

// The ladder has a step above step `t`.
fn has_more(t: u32) -> bool {
  return t < 4u && round.more[t] > budget_at(t);
}

// Past its budget: its first units (where its group was not given them)
// or the next step of the ladder, if the pool has it.
fn promote() -> bool {
  var level = budget_at(tier);
  var up = 0u;
  if budget >= level {
    if !has_more(tier) {
      return false;
    }
    level = round.more[tier];
    up = 1u;
  }
  if !take(level - budget) {
    return false;
  }
  if lit.spare != 0u {
    atomicAdd(&left[5u + min(tier, 3u)], 1u);
  }
  tier += up;
  budget = level;
  return true;
}

// Count the ray's work where asked. The formula march reports each piece
// to its box's answer buffer and leaves the pixel itself to the settle pass.
fn count_work() {
  if lit.spare != 0u {
    atomicMax(&left[1], spent);
    atomicAdd(&left[2], (spent - spent_before + 15u) >> 4u);
  }
}

// Mark pixel `i` unfinished and queue it for a later round (or tally it if past the ladder's top).
fn leave_pixel(i: u32) {
  gbuf[i].flags |= UNFINISHED;
  if halt == DEFER {
    // (Left by the quick march: the next round's proving march draws it.)
    atomicAdd(&left[13], 1u);
    let k = atomicAdd(&left[0], 1u);
    atomicStore(&left[LEFT_AT + k], i);
  } else if BOUNDED {
    if !has_more(tier) {
      atomicAdd(&left[3], 1u);
    } else {
      let k = atomicAdd(&left[0], 1u);
      atomicStore(&left[LEFT_AT + k], i);
    }
  }
}

// The ray's work done. A ray that ran out is marked and put on the next
// round's list, or only counted if it is past the ladder's top.
fn end_work(i: u32) {
  if BOUNDED {
    count_work();
  }
  if ran_out() {
    // The composite also needs this when paint ran out and left image[i]
    // unwritten. A later round traces the pixel afresh.
    leave_pixel(i);
  }
}

// eye.w is zero for a pinhole, or the distance to the plane whose scale
// stays fixed in parallel projection. Keep hit distances relative to each
// pixel's origin, and instance transforms relative to the shared camera.
var<private> pixel_origin: vec3f;

fn pixel_dir(p: vec2u) -> vec3f {
  let px = (2.0 * (f32(p.x) + 0.5) / f32(cam.width) - 1.0) * cam.aspect * cam.scale;
  let py = (1.0 - 2.0 * (f32(p.y) + 0.5) / f32(cam.height)) * cam.scale;
  if cam.eye.w > 0.0 {
    // The jitter and tile centre in fwd move the origin, never the direction.
    let x = px + dot(cam.fwd.xyz, cam.right.xyz);
    let y = py + dot(cam.fwd.xyz, cam.up.xyz);
    pixel_origin = (cam.right.xyz * x + cam.up.xyz * y) * cam.eye.w;
    return normalize(cross(cam.up.xyz, cam.right.xyz));
  }
  let dd = cam.fwd.xyz + cam.right.xyz * px + cam.up.xyz * py;
  return dd * (1.0 / sqrt(dot(dd, dd)));
}

fn no_hit() -> Hit {
  return Hit(3.4028234663852886e38, 0.0, 0.0, 0.0, -1, -1);
}

// The placed bodies of one kind whose bounds a ray meets, one at a time,
// nearer first (shader.wgsl's own loop over the scene's tree, here over the
// tree that starts at `root`: the solid bodies' or the clear ones'. A ray
// meets one kind, never both: light passes clear walls, and the eye's ray
// notes them apart). `leaves_from` starts it (a root of NONE: a tree with
// nothing in it, which the walk leaves at once); `next_leaf` gives the next
// placed body whose bounds overlap the ray (from `o`, the same each call)
// from `near` to `reach`, or -1, and where that overlap begins in `leaf_t`.
// (Of the ray's direction a walk keeps one over it, `inv`, whose signs are
// its own.)
// A child's bounds are met with its parent, and the walk goes on into the
// nearer with it in hand, neither read nor met again; the farther is kept
// (`stack`: its index alone) and read and met again once popped, which is
// cheaper than carrying where the ray comes into it (a stack of pairs cost
// Apple's M4 a third of a millisecond in the eye's pass). `node`: where a walk
// stopped (past its budget, or the root not yet begun) goes on, read and
// met again.
struct Leaves {
  inv: vec3f,
  sp: u32,
  node: u32,
  stack: array<u32, TREE_STACK>,
}
var<private> leaf_t: f32;
const NONE: u32 = 0xffffffffu;
// The walk's way back up in the group's memory, a column a thread
// (`STACK_SHARED`: where the formulas' registers leave room). A thread's
// own array, indexed as it runs, is kept in device
// memory on Apple's M4, and the walk's every push and pop went there.
var<workgroup> g_stack: array<u32, STACK_WORDS>;
fn stack_push(w: ptr<function, Leaves>, v: u32) {
  if STACK_SHARED {
    g_stack[(*w).sp * GROUP_SIZE + (f_lane & (GROUP_SIZE - 1u))] = v;
  } else {
    (*w).stack[(*w).sp] = v;
  }
  (*w).sp++;
}
fn stack_pop(w: ptr<function, Leaves>) -> u32 {
  (*w).sp--;
  if STACK_SHARED {
    return g_stack[(*w).sp * GROUP_SIZE + (f_lane & (GROUP_SIZE - 1u))];
  }
  return (*w).stack[(*w).sp];
}
fn leaves_from(w: ptr<function, Leaves>, root: u32, d: vec3f) {
  (*w).inv = safe_inv(d);
  leaves_again(w, root);
}
// The same walk's ray (its `inv` kept) through another tree.
fn leaves_again(w: ptr<function, Leaves>, root: u32) {
  (*w).sp = 0u;
  (*w).node = root;
}
fn box_entry_normal(lo: vec3f, d: vec3f) -> vec3f {
  if lo.x >= lo.y && lo.x >= lo.z {
    return vec3f(select(-1.0, 1.0, d.x < 0.0), 0.0, 0.0);
  }
  if lo.y >= lo.z {
    return vec3f(0.0, select(-1.0, 1.0, d.y < 0.0), 0.0);
  }
  return vec3f(0.0, 0.0, select(-1.0, 1.0, d.z < 0.0));
}
// Where a ray from `o` (`inv`: one over its direction) comes into a node's
// bounds and leaves them.
fn node_span(o: vec3f, inv: vec3f, nd: TNode) -> vec2f {
  let ta = (nd.lo - o) * inv;
  let tb = (nd.hi - o) * inv;
  let lo = min(ta, tb);
  let hi = max(ta, tb);
  return vec2f(max(max(max(lo.x, lo.y), lo.z), 0.0), min(min(hi.x, hi.y), hi.z));
}
// The same along a walk: a moving picture's (`FAST_F32`) in one multiply-add
// a slab, with `noi` = -o * inv worked once a walk; a resting one's exactly
// as `node_span`.
fn walk_span(o: vec3f, noi: vec3f, inv: vec3f, nd: TNode) -> vec2f {
  if FAST_F32 {
    let ta = fma(nd.lo, inv, noi);
    let tb = fma(nd.hi, inv, noi);
    let lo = min(ta, tb);
    let hi = max(ta, tb);
    return vec2f(max(max(max(lo.x, lo.y), lo.z), 0.0), min(min(hi.x, hi.y), hi.z));
  }
  return node_span(o, inv, nd);
}
// Whether a ray in bounds from s.x to s.y is in them between near and reach
// (allowing for the same far-eye rounding as the body's own bounds test).
fn span_meets(s: vec2f, near: f32, reach: f32) -> bool {
  return s.y >= s.x && s.x < reach && (s.y >= near || s.y * 1.000001 >= near);
}

// (-2: the ray's work is past its budget; asked again after `more_work`,
// it goes on where it stopped. -3: sub-pixel hierarchical LOD proxy node hit
// updated `res` and tightened `best` without descending its subtree.)
fn next_leaf(w: ptr<function, Leaves>, o: vec3f, near: f32, reach: f32, lod_rad: f32) -> i32 {
  if near >= reach {
    return -1;
  }
  // (`USE_LOD`: a pass that may be given a proxy's size, frame.rs `Switches::no_lod`.)
  let lod = USE_LOD && lod_rad > 0.0 && !capping;
  // (A proxy must not straddle the slice's far side, where one is set.)
  let sliced = USE_LOD && any(lit.slice.xyz != vec3f(0.0));
  // The node in hand (`idx`, read into `nd`): the ray meets its bounds from
  // `span.x` to `span.y`. `held`: read and met; else to be read (NONE: the
  // nearest kept) and met.
  let inv = (*w).inv;
  let noi = -o * inv;
  var idx = (*w).node;
  (*w).node = NONE;
  var nd: TNode;
  var span = vec2f(0.0);
  var held = false;
  let max_guard = 2u << TREE_STACK;
  for (var guard = 0u; guard < max_guard; guard++) {
    if !held {
      if idx == NONE {
        if (*w).sp == 0u {
          return -1;
        }
        idx = stack_pop(w);
      }
      nd = tlas_node(idx);
      span = walk_span(o, noi, inv, nd);
      if !span_meets(span, near, reach) {
        // (Passed: the ray's reach has since come in front of it.)
        idx = NONE;
        continue;
      }
      held = true;
    }
    if !spend(1u) {
      (*w).node = idx;
      return -2;
    }
    // Hierarchical LOD proxy shortcut (eye rays only): when an entire TLAS subtree
    // (or tiny leaf) projects smaller than `lod_rad` radians and does not straddle
    // a slice boundary (`!capping && tn > near && (slice off || tf <= reach)`),
    // collapse it into an O(1) prefiltered proxy hit using the dominant representative
    // instance packed in `nd.b >> 2u` (0 extra storage buffers, 0 extra VRAM).
    // (Squared: no square root a node.)
    if lod && span.x > near && (!sliced || span.y <= reach) {
      let e = nd.hi - nd.lo;
      let r = span.x * lod_rad;
      if dot(e, e) <= r * r {
        let rep = select(nd.b >> 2u, nd.a, nd.b == NONE);
        let n = box_entry_normal(min((nd.lo - o) * (*w).inv, (nd.hi - o) * (*w).inv), (*w).inv);
        best = span.x;
        // Hit layout: (t, nx, ny, nz, cell, inst); its normal already given.
        res = Hit(span.x, n.x, n.y, n.z, 0, i32(rep));
        win_need_normal = false;
        return -3;
      }
    }
    if nd.b == NONE {
      leaf_t = max(span.x, near);
      return i32(nd.a);
    }
    // (What is wanted of the node in hand taken before its children are
    // read: it is not held beside them.)
    let kids = nd.a;
    let axis = nd.b & 3u;
    let ca = tlas_node(kids);
    let cb = tlas_node(kids + 1u);
    let sa = walk_span(o, noi, inv, ca);
    let sb = walk_span(o, noi, inv, cb);
    let hit_a = span_meets(sa, near, reach);
    let hit_b = span_meets(sb, near, reach);
    var to_b = hit_b;
    if hit_a & hit_b {
      // Only two hits need ordering. A negative ray along the split axis gives B the tie.
      to_b = select(sb.x < sa.x, sb.x <= sa.x, inv[axis] < 0.0);
      stack_push(w, kids + u32(!to_b));
    }
    // Into the nearer child met, in hand: neither read nor met again.
    if hit_a | hit_b {
      idx = kids + u32(to_b);
      span = select(sa, sb, to_b);
      if to_b {
        nd = cb;
      } else {
        nd = ca;
      }
    } else {
      idx = NONE;
      held = false;
    }
  }
  return -1;
}
// The first surface of the bodies of the tree at `root` along the ray from
// `ray_from` (`res`; `best` is how far the ray reaches). `any`: the first
// hit found ends it.
// Past its budget, the walk asks for more in one place, at the top of its
// loop, and a body it stopped in is walked again from its start (`redo`).
// (Each place it is asked, and each call of a walk, is code the compiler
// makes again: asked in three places, the passes were a quarter to twice
// slower where no ray ran out.)
// `walk_first`: a body to walk before the tree's (-1: none), for a ray that
// has a guess at its hit (the eye's in a moving picture: reproj_seed.wgsl).
// Hit there, the ray's reach is that hit before the tree is walked, and each
// body in front is left at it; the tree's walk passes the body by.
var<private> walk_first: i32 = -1;
//DEPTH: var<private> walk_limit: f32 = 1e30;
//DEPTH: var<private> walk_accept: f32;
fn walk_scene(d: vec3f, root: u32, any: bool) {
  var w: Leaves;
  leaves_from(&w, root, d);
  walk_scene_with(&w, d, any);
}
// The same, its walk `w` begun (`leaves_from`) by the caller, which may walk
// it on through another tree after (the eye's: `clear_bounds_with`).
fn walk_scene_with(w: ptr<function, Leaves>, d: vec3f, any: bool) {
  let o = cam.eye.xyz + ray_from;
  // Keep lamp/shadow rays (`any`) exact so oblique shadows never stretch a proxy footprint.
  let lod_rad = select(bitcast<f32>(round.spare.y), 0.0, any);
  let first = walk_first;
  var redo = first;
  loop {
    if halt != 0u && !more_work() {
      return;
    }
    var ii = redo;
    redo = -1;
    if ii < 0 {
      var reach = best;
//DEPTH:       reach = min(reach, walk_limit);
      ii = next_leaf(w, o, clip_t, reach, lod_rad);
      if ii == -2 {
        continue;
      }
      if ii == -3 {
        if any {
          return;
        }
        continue;
      }
      if ii < 0 {
        return;
      }
      if ii == first {
        continue;
      }
    }
    instance(u32(ii), d);
//DEPTH:     // A skipped body could have clipped a marginal hit and changed the
//DEPTH:     // rest of the walk. Require the first hit to clear the margin. From
//DEPTH:     // then on the same hit bounds both walks, so the trial is over.
//DEPTH:     if walk_limit < 1e30 && res.cell >= 0 {
//DEPTH:       if best + 2.0 * held(best) >= walk_accept { return; }
//DEPTH:       walk_limit = 1e30;
//DEPTH:     }
    if halt != 0u {
      redo = ii;
    } else if any && res.cell >= 0 {
      return;
    }
  }
}
// The ray's work is past its budget: more, if a ticket for it is left;
// else RAN_OUT, and false.
fn more_work() -> bool {
  if !BOUNDED {
    return false;
  }
  // (Once refused, refused: a later ask could be given what another ray
  // just handed back, and a pixel whose walk was cut short taken as whole.)
  if ran_out() || !promote() {
    halt = max(halt, RAN_OUT);
    return false;
  }
  halt = 0u;
  return true;
}
// How far along a ray from the eye the nearest clear body's bounds begin
// (1e30: it meets none). When `stop_first` is true, returns on the first
// clear body overlapping `kept` (only whether any clear body lies before
// the solid hit is needed).
// Along the ray of walk `w` (its `inv` alone kept: the stack and node are
// begun again here).
// The root's bounds are met first, before the stack is touched: most of a
// picture's rays pass every clear body by (or meet one alone), and are done
// in a few multiplies.
fn clear_bounds_with(w: ptr<function, Leaves>, kept: vec2f, stop_first: bool) -> f32 {
  if lit.clear == NONE || !(kept.x < kept.y) || (lit.flags & CLEAR) == 0u {
    return 1e30;
  }
  if halt != 0u && !more_work() {
    return 1e30;
  }
  let o = cam.eye.xyz + pixel_origin;
  let root = tlas_node(lit.clear);
  let rs = node_span(o, (*w).inv, root);
  if !span_meets(rs, kept.x, kept.y) {
    return 1e30;
  }
  if root.b == NONE {
    return max(rs.x, kept.x);
  }
  leaves_again(w, lit.clear);
  var near = 1e30;
  loop {
    if halt != 0u && !more_work() {
      break;
    }
    let k = next_leaf(w, o, kept.x, min(near, kept.y), 0.0);
    if k == -2 {
      continue;
    }
    if k < 0 {
      break;
    }
    near = leaf_t;
    if stop_first {
      break;
    }
  }
  return near;
}

// The look of the box just hit (`res`): its body's.
fn look_of_hit() -> u32 {
  return irec_at(u32(res.inst)).y;
}

// How far along a pixel's ray the floor is, or 1e30.
fn floor_t(d: vec3f) -> f32 {
  if (lit.flags & GROUND) != 0u && d.z < 0.0 {
    let t = (lit.sky_e.w - cam.eye.z - pixel_origin.z) / d.z;
    if t > 0.0 {
      return t;
    }
  }
  return 1e30;
}

// An sRGB colour as light.
fn linear(c: vec3f) -> vec3f {
  return select(pow((c + 0.055) / 1.055, vec3f(2.4)), c / 12.92, c <= vec3f(0.04045));
}

// The sky a surface sees (never the camera): brightest overhead, a band of
// haze at the horizon, the floor's own bounce below.
// x to the fifth (Schlick's Fresnel) in three multiplies, not a pow's log and exp.
fn pow5(x: f32) -> f32 {
  let x2 = x * x;
  return x2 * x2 * x;
}
fn sky(d: vec3f) -> vec3f {
  if d.z < 0.0 {
    return vec3f(0.30) * select(0.6, 1.0, (lit.flags & GROUND) != 0u);
  }
  let h = pow(1.0 - d.z, 4.0);
  return vec3f(0.68, 0.75, 0.88) * (1.0 - h) + vec3f(1.05, 1.0, 0.95) * h;
}

// The surface a pixel shows, as the colours see it: the first solid surface
// or the floor where that is nearer; `n` faces the eye.
struct Seen {
  hit: bool,
  ground: bool,
  t: f32,
  n: vec3f,
}
// What single precision holds a point at distance t from the eye to: four
// of its steps there (each at most 2^-23 of t). A ray set off from a
// surface at t is moved this much more past a clear face, and twice this
// much more off a lit surface, or rounding can put it back on the near
// side: at 71 m a step is 0.008 mm, and the 0.001 mm on and the 0.0004 mm
// off (the small model's `eps`) were lost in it (tests/lit.rs, "far, 71 m"
// and "plates, 71 m": 113 tints of 125, and 2,340 lamp answers of 29,519,
// wrong without it). Close up it is nothing: 0.0001 mm at 100 mm.
fn held(t: f32) -> f32 {
  return 4.8e-7 * abs(t);
}
fn seen(g: G, d: vec3f) -> Seen {
  var s = Seen(g.inst >= 0, false, g.t, vec3f(0.0, 0.0, 1.0));
  let tg = floor_t(d);
  if tg < 1e30 && tg < select(3.4028234663852886e38, g.t, s.hit) {
    s = Seen(true, true, tg, vec3f(0.0, 0.0, 1.0));
  } else if s.hit {
    let n = vec3f(g.nx, g.ny, g.nz);
    s.n = select(n, -n, dot(n, d) > 0.0);
  }
  return s;
}
// How far the floor has faded into the backdrop at a point `p` from the eye
// (1: wholly, and what lights it no longer shows).
fn faded(p: vec3f) -> f32 {
  let q = cam.eye.xyz + p - lit.centre.xyz;
  let f = min(1.0, sqrt(q.x * q.x + q.y * q.y) / lit.centre.w);
  return f * f * (3.0 - 2.0 * f);
}

// The cut (lib.rs `SlicePlane`): what of a ray from `o` (from the eye, mm)
// along `d` is in the half kept: from x to y along it (x > y: none of it).
// (0, 1e30) where nothing is cut. The ray's height over the plane is
// worked out from the eye (`slice.w`, in double on the CPU): at 10 m from
// the plane's point it is still good to a single's last digit.
fn slice_span(o: vec3f, d: vec3f) -> vec2f {
  let n = lit.slice.xyz;
  if all(n == vec3f(0.0)) {
    return vec2f(0.0, 1e30);
  }
  let h0 = dot(o, n) + lit.slice.w;
  let dn = dot(d, n);
  if h0 >= 0.0 {
    return vec2f(0.0, select(1e30, min(-h0 / dn, 1e30), dn < 0.0));
  }
  if dn <= 0.0 {
    return vec2f(1e30, -1.0);
  }
  return vec2f(min(-h0 / dn, 1e30), 1e30);
}
// A walk of a ray from `o` along `d` cut to the half kept (shader.wgsl
// `clip_t`): where it begins is set, and where it ends returned (for
// `best`; below zero: nothing of it kept). `caps`: a ray that comes into
// the half kept inside a body's material has its hit there, on the cut.
// The eye and occlusion rays see caps. Lamp and clear wall rays are only
// clipped: a lamp ray off a cut face that heads into the half kept goes
// through the solid's own material, and is stopped by it as it should be.
fn slice_walk(o: vec3f, d: vec3f, caps: bool) -> f32 {
  let s = slice_span(o, d);
  clip_t = min(s.x, 1e30);
  capping = caps && s.x > 0.0 && s.x < 1e30;
  cap_n = -lit.slice.xyz;
  return s.y;
}

// How far on a thread's next item is where each group has `each` of a list
// longer than the dispatch. A dispatch that is not told its size (D3D12's
// indirect ones read 0) ends after a thread's first: the rest is left for
// the next round, where a step of 0 would never end and hang the GPU.
fn group_stride(each: u32, groups: vec3u) -> u32 {
  let n = each * groups.x * groups.y;
  return select(n, 0x7fffffffu, n == 0u);
}
