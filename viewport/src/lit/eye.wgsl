// Pass 1, every pixel: the first solid surface along its ray. Clear and
// ghosted bodies are not met, only their bounds: a pixel whose ray crossed
// them is marked for the pass that follows it through (sheets.wgsl). A ray
// that runs out of its round's work is marked unfinished and left for a
// round with more (common.wgsl `Round`).
//
// Where parts are drawn from their formula in passes of their own (`//Q:`,
// formula_walk.wgsl), a ray that comes to such a box waits for its march;
// `eye_again` walks the pixels a march put back, from where they were.
// (`//N:`: the lines for a walk that does not. `//P:`: with a moving picture's
// body guesses from the picture before, lit/pre.rs.)

//P: // The bodies to walk first (reproj_seed.wgsl; active where `cam.right.w` is set).
//P: @group(0) @binding(32) var seeds: texture_2d<u32>;

// The clear walls' pass draws a set of rows a tile of 8 x 8 pixels a group,
// and only the tiles with a marked pixel in them (sheets.wgsl `sheets_tiled`):
// a group of this pass is such a tile. The first of its threads whose ray
// crossed a clear or ghosted body's bounds before what is behind lists the
// tile (`g_tile`: listed), counted at left[9] and put down from the end of
// `left`, clear of the pixels left for the next round (lit/mod.rs `left_words`).
var<workgroup> g_tile: atomic<u32>;
var<private> eye_clear: bool = false;

@compute @workgroup_size(8, 8)
fn eye(@builtin(global_invocation_id) id: vec3u, @builtin(local_invocation_index) lane: u32, @builtin(workgroup_id) wg: vec3u) {
  if lane == 0u {
    atomicStore(&g_tile, 0u);
  }
  begin_group(lane, wg.x + 65536u * wg.y);
  if !BOUNDED {
    // (Every thread starts after that store: `begin_group` waits for it only where work is bounded.)
    workgroupBarrier();
  }
  eye_pixel(id);
  if eye_clear && (!BOUNDED || round.listed == 0u) && atomicExchange(&g_tile, 1u) == 0u {
    let k = atomicAdd(&left[9], 1u);
    if LEFT_AT + cam.width * cam.height + k < arrayLength(&left) {
      atomicStore(&left[arrayLength(&left) - 1u - k], wg.x | (wg.y << 16u));
    }
  }
  end_group();
}
fn eye_pixel(id: vec3u) {
  let px = pixel_of(id);
  if px.x == 0xffffffffu {
    return;
  }
  let i = px.y * cam.width + px.x;
//Q:   fslot = slot_of(id);
//Q:   if !BOUNDED {
//Q:     eye_ray(i, px, false, false);
//Q:     return;
//Q:   }
//Q:   var again = false;
//Q:   if carry_in(fslot) {
//Q:     if (fjob_flags(fslot) & F_EYE_DONE) != 0u {
//Q:       // (Its eye's answer stands from the round before; the lamp's waits.)
//Q:       gbuf[i].flags &= ~UNFINISHED;
//Q:       return;
//Q:     }
//Q:     again = true;
//Q:   }
//Q:   eye_ray(i, px, again, false);
//N:   eye_ray(i, px, false, false);
}
//Q: // A later round: the pixels the formula's march put back.
//Q: @compute @workgroup_size(64)
//Q: fn eye_again(@builtin(global_invocation_id) gid: vec3u, @builtin(local_invocation_index) lane: u32, @builtin(workgroup_id) wg: vec3u, @builtin(num_workgroups) nw: vec3u) {
//Q:   begin_group(lane, wg.x + nw.x * wg.y);
//Q:   let slot = walk_slot(gid.x + 64u * nw.x * gid.y);
//Q:   if slot != 0xffffffffu {
//Q:     fslot = slot;
//Q:     let i = pixel_at(slot);
//Q:     eye_ray(i, vec2u(i % cam.width, i / cam.width), true, true);
//Q:   }
//Q:   end_group();
//Q: }
fn eye_ray(i: u32, px: vec2u, again: bool, later: bool) {
  let d = pixel_dir(px);
  begin_work();
  ray_from = pixel_origin;
  seam = true;
  // (Cut: from where the ray comes into the half kept, a hit on the cut
  // where that is in a body's material; to where it leaves it.)
  let kept = slice_walk(ray_from, d, true);
  best = kept;
  unsure_from = 1e30;
  band_from = 1e30;
  defer_from = 1e30;
  res = no_hit();
  win_need_normal = false;
  var seed = 1e30;
//Q:   park_begin(again, later);
//Q:   if again {
//Q:     // (What this pass does uncounted, paid for in a round after the first.)
//Q:     while !spend(16u) && more_work() {
//Q:     }
//Q:     let g = gbuf[i];
//Q:     if g.inst >= 0 {
//Q:       seed = g.t;
//Q:       best = seed;
//Q:     }
//Q:   }
//P:   // (A moving picture's guess, reproj_seed.wgsl: the body walked first.)
//P:   walk_first = -1;
//P:   if cam.right.w != 0.0 && !again && !capping {
//P:     let raw = textureLoad(seeds, vec2i(px), 0).x;
//P:     walk_first = select(i32(raw), i32(raw & 0xffffu) - 1, cam.right.w == 1.0);
//P:   }
  // (One walk for the solid bodies and, after, the clear ones' bounds: its
  // ray's `inv` kept, one walk's state in the pass, not three.)
  var w: Leaves;
  leaves_from(&w, lit.solid, d);
//DEPTH:   // A previous sample's depth can prune whole subtrees. Keep the normal
//DEPTH:   // visit order (including ties) and give each body the real best hit.
//DEPTH:   // Allow some room for jitter. If no hit stands clearly in front of
//DEPTH:   // the limit, discard the trial and walk again without it.
//DEPTH:   if lit.sample > 1u && lit.solid != NONE && cam.right.w == 0.0 && all(lit.slice.xyz == vec3f(0.0)) && bitcast<f32>(round.spare.y) == 0.0 {
//DEPTH:     let last = gbuf[i];
//DEPTH:     let root = tlas_node(lit.solid);
//DEPTH:     // The tree uses world singles, the bodies a split eye. Inside 8192 mm
//DEPTH:     // their two half-ulp errors fit within the bounds' 0.001 mm pad.
//DEPTH:     if last.inst >= 0 && last.t > 0.0 && all(max(abs(cam.eye.xyz), max(abs(root.lo), abs(root.hi))) < vec3f(8192.0)) {
//DEPTH:       // A crossing can precede its box by WIN of the span. Allow for
//DEPTH:       // that on both the skipped body and the one the trial finds.
//DEPTH:       let margin = WIN * length(root.hi - root.lo);
//DEPTH:       walk_limit = last.t * 1.02 + margin;
//DEPTH:       walk_accept = last.t * 1.02 - margin;
//DEPTH:     }
//DEPTH:   }
//DEPTH:   loop {
  walk_scene_with(&w, d, false);
//DEPTH:     if walk_limit >= 1e30 { break; }
//DEPTH:     walk_limit = 1e30;
//DEPTH:     best = kept;
//DEPTH:     res = no_hit();
//DEPTH:     win_need_normal = false;
//DEPTH:     leaves_again(&w, lit.solid);
//DEPTH:   }
  // (The hit's normal, put off from each box hit to the one that stands.)
  finish_normal(d);
//P:   walk_first = -1;
//K:   changing_normal(d);
  // (A box left by the quick march with nothing nearer: drawn again.)
  if defer_from < 1e30 && (res.cell < 0 || defer_from <= res.t) && !ran_out() {
    halt = DEFER;
  }
  var hit_t = select(seed, res.t, res.cell >= 0);
  var look = 0u;
  if res.cell >= 0 {
    look = look_of_hit();
  }
  // (As far as the clear walls' pass looks: sheets.wgsl `far`. Nothing
  // behind, 1e30: held of 1e20, which leaves it 1e30. A march can only bring
  // the hit nearer, so bounding by the current hit errs on the side of looking.)
  var reach = best;
//Q:   reach = hit_t;
  let behind = min(reach, floor_t(d));
  let clear_far = min(kept, behind + 2e-3 + held(min(behind, 1e20)));
  var near = 1e30;
  // (Where a formula's march waits, every clear body's: the nearest; else
  // only whether one is before.)
  var stop_first = true;
//Q:   stop_first = !(f_n > 0u || f_full);
//Q:   if again {
//Q:     near = fjob_load(fslot).near;
//Q:   } else if !ran_out() {
  near = clear_bounds_with(&w, vec2f(clip_t, clear_far), stop_first);
//Q:   }
  // (Marked for the clear walls' pass, its tile with it: a march can only
  // bring the hit nearer, so a pixel that waits for one is marked no more
  // often than its tile is listed.)
  eye_clear = near < behind + 2e-3 + held(min(behind, 1e20));
//Q:   if (f_n > 0u || f_full) && !ran_out() {
//Q:     // A box of a part drawn from its formula to march first: what the
//Q:     // walk found stands for now, the pixel waits.
//Q:     if res.cell >= 0 || !again {
//Q:       gbuf[i] = G(res.t, res.nx, res.ny, res.nz, res.inst, look, 0u, 0u);
//Q:     }
//Q:     fjob_set_near(fslot, near);
//Q:     park(min(hit_t, kept), 0u);
//Q:     end_work(i);
//Q:     return;
//Q:   }
  var flags = 0u;
  if eye_clear {
    flags |= 1u;
  }
  // (An unsure answer of a part drawn from its formula: marked and counted.)
  band_unsure(hit_t, false);
  if unsure_from < 1e30 && (hit_t >= 1e30 || unsure_from <= hit_t) && !ran_out() {
    flags |= UNSURE;
    atomicAdd(&left[11], 1u);
  }
  end_work(i);
  if ran_out() {
    gbuf[i] = G(1e30, 0.0, 0.0, 1.0, -1, 0u, UNFINISHED, 0u);
    return;
  }
//Q:   if res.cell < 0 && seed < 1e30 {
//Q:     // (The hit a march found in a round before stands.)
//Q:     gbuf[i].flags = flags;
//Q:     return;
//Q:   }
  gbuf[i] = G(res.t, res.nx, res.ny, res.nz, res.inst, look, flags, 0u);
}
