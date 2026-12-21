// Pass 4, every pixel: whether its surface sees the lamp. One ray to it,
// the first hit of any solid body ending it (clear and ghosted bodies cast
// none: they are not in the solid tree). The colours (shade.wgsl) read the answer: 0 the lamp
// does not reach it, 1 it does, 2 no ray was needed (no surface, the
// surface faces away, the floor has faded there, or no shadows are drawn),
// 3 not reaching it and 4 reaching it, unsure (a part drawn from its
// formula left a stretch unproved before the answer: shapes.rs
// `changing_cross`).
//
// Where parts are drawn from their formula in passes of their own (`//Q:`,
// formula_walk.wgsl: a fitted body's refused boxes too), a ray that comes
// to such a box with no solid wall on its way waits for the box's march;
// `lamp_again` walks the pixels a march put back. (`//N:`: the lines for a
// (`//N:`: the lines for a walk that does not.)
// Lamp answer is stored in gbuf[i].sun (low byte: visibility, bits 16..31: blocker inst + 1).
//
// A moving picture's quad pass (`lamp_half`) parks its one ray the same way
// (`//QM:`, the browser's moving lamp built parked): the quad's pixels that
// want the answer ride in its slot's `near` (formula_walk.wgsl `fjob_set_quad`),
// lit meanwhile, and the march's answer is put to each of them (`fsun_put`).
//P: // The bodies to walk first (reproj_seed.wgsl; high 16 bits hold the previous blocker when `cam.right.w == 1.0`).
//P: @group(0) @binding(32) var seeds: texture_2d<u32>;

@compute @workgroup_size(8, 8)
fn lamp(@builtin(global_invocation_id) id: vec3u, @builtin(local_invocation_index) lane: u32, @builtin(workgroup_id) wg: vec3u) {
  begin_group(lane, wg.x + 65536u * wg.y);
  lamp_pixel(id);
  end_group();
}
fn lamp_pixel(id: vec3u) {
  let px = pixel_of(id);
  if px.x == 0xffffffffu {
    return;
  }
  let i = px.y * cam.width + px.x;
  let g = gbuf[i];
  if (g.flags & UNFINISHED) != 0u {
    return;
  }
//Q:   fslot = slot_of(id);
//Q:   var again = false;
//Q:   if carry_in(fslot) && (fjob_flags(fslot) & F_LAMP) != 0u {
//Q:     again = true;
//Q:   }
//Q:   lamp_ray(i, px, g, again, false);
//N:   lamp_ray(i, px, g, false, false);
}
//Q: // A later round: the pixels the formula's march put back.
//Q: @compute @workgroup_size(64)
//Q: fn lamp_again(@builtin(global_invocation_id) gid: vec3u, @builtin(local_invocation_index) lane: u32, @builtin(workgroup_id) wg: vec3u, @builtin(num_workgroups) nw: vec3u) {
//Q:   begin_group(lane, wg.x + nw.x * wg.y);
//Q:   let slot = walk_slot(gid.x + 64u * nw.x * gid.y);
//Q:   if slot != 0xffffffffu {
//Q:     fslot = slot;
//Q:     let i = pixel_at(slot);
//Q:     lamp_ray(i, vec2u(i % cam.width, i / cam.width), gbuf[i], true, true);
//Q:   }
//Q:   end_group();
//Q: }
fn lamp_ray(i: u32, px: vec2u, g: G, again: bool, later: bool) {
  let d = pixel_dir(px);
  begin_work();
  let s = seen(g, d);
  let l = lit.sun.xyz;
  var k = 2u;
  if s.hit && (lit.flags & SHADOW) != 0u && dot(s.n, l) > 0.0 && !(s.ground && faded(pixel_origin + d * s.t) >= 1.0) {
    if (lit.flags & GROUND) != 0u && l.z < 0.0 {
      k = 0u; // (a lamp below the floor lights nothing)
    } else {
      ray_from = pixel_origin + d * s.t + s.n * (lit.eps + 2.0 * held(s.t)) + l * 1e-3;
      // A box the ray comes into already in material stops it there
      // (near-real's rule, as the eye's rays have it). Without it such a box
      // let the lamp ray through, and the printer's shadows sparkled (the
      // picture review of 2026-11-14, fault 4): of the 851 lamp answers the
      // rule changes over its opening view and nine close-ups, the kernel
      // has a wall on every one; on a 1,155-body robot's nine cameras it changes none
      // (README, "The seam rule for lamp rays").
      seam = true;
      unsure_from = 1e30;
      band_from = 1e30;
      defer_from = 1e30;
//K:       // (A part drawn from its formula: any crossing stops the ray.)
//K:       cross_any = true;
      // (Cut: only what is in the half kept stops it. Off a cut face the
      // lamp is seen only across the cut, where nothing is.)
      let kept = slice_walk(ray_from, l, false);
      best = kept;
      res = no_hit();
//P:       // (The blocker this pixel's ray met in the picture before, walked first: a
//P:       // resting picture's next sample, or a moving one's. Not a walk taken up again.)
//P:       walk_first = -1;
//P:       if cam.right.w == 1.0 && lit.solid != NONE && !again {
//P:         walk_first = i32(textureLoad(seeds, vec2i(px), 0).x >> BLOCKER_SHIFT) - 1;
//P:       }
//Q:       park_begin(again, later);
//Q:       if again {
//Q:         // (What this pass does uncounted, paid for in a round after the first.)
//Q:         while !spend(16u) && more_work() {
//Q:         }
//Q:       }
      walk_scene(l, lit.solid, true);
//P:       walk_first = -1;
      if defer_from < 1e30 && (res.cell < 0 || defer_from <= res.t) && !ran_out() {
        halt = DEFER;
      }
//Q:       if (f_n > 0u || f_full) && res.cell < 0 && !ran_out() {
//Q:         // (No solid wall on its way, a box marched with a formula: the
//Q:         // pixel waits. A first walk's slot stands for its pixel alone: no
//Q:         // quad a moving picture before left in it; a later one's keeps it.)
//Q:         if !later {
//Q:           fjob_set_quad(fslot, 0u);
//Q:         }
//Q:         park(max(kept, 0.0), F_LAMP);
//Q:         end_work(i);
//Q:         return;
//Q:       }
//Q:       if later && ran_out() && fjob_quad(fslot) != 0u {
//Q:         // (A moving quad's ray out of work: its pixels stay lit, as parked.)
//Q:         return;
//Q:       }
      end_work(i);
      if ran_out() {
        gbuf[i].flags = g.flags | UNFINISHED;
        return;
      }
      // (Unsure, a part drawn from its formula left so before the answer: 3
      // stopped, 4 free.)
      band_unsure(select(1e30, res.t, res.cell >= 0), true);
      let unsure = unsure_from < 1e30 && (res.cell < 0 || unsure_from <= res.t);
      k = select(select(1u, 4u, unsure), select(0u, 3u, unsure), res.cell >= 0);
      if res.cell >= 0 && res.inst >= 0 && u32(res.inst) < BLOCKER_MAX {
        k |= (u32(res.inst) + 1u) << BLOCKER_SHIFT;
      }
      if unsure {
        atomicAdd(&left[12], 1u);
      }
    }
  }
//Q:   if later {
//Q:     // (A later round's: to the moving quad its ray stood for too.)
//Q:     fsun_put(fslot, i, k);
//Q:     return;
//Q:   }
  gbuf[i].sun = k;
}
//M: // Moving-frame half-resolution shadow pass: one shadow ray per 2x2 pixel quad,
//M: // from its first sunlit pixel (a part's before the floor's), taken from a corner
//M: // that turns each moving frame (`cam.up.w`: web/src/renderer.ts), so over four
//M: // frames each pixel's own ray is traced and quad boundaries do not grid-lock.
//M: // Back-facing and sky pixels keep 2, no shadow bled across to them.
//M: @compute @workgroup_size(8, 8)
//M: fn lamp_half(@builtin(global_invocation_id) id: vec3u, @builtin(local_invocation_index) lane: u32, @builtin(workgroup_id) wg: vec3u) {
//M:   begin_group(lane, wg.x + 65536u * wg.y);
//M:   lamp_quad(id);
//M:   end_group();
//M: }
//M: fn lamp_quad(id: vec3u) {
//M:   let x0 = id.x * 2u;
//M:   let y0 = round.y0 + id.y * 2u;
//M:   let y_end = min(round.y0 + round.rows, cam.height);
//M:   if x0 >= cam.width || y0 >= y_end {
//M:     return;
//M:   }
//M:   let l = lit.sun.xyz;
//M:   let shadows = (lit.flags & SHADOW) != 0u;
//M:   let has_ground = (lit.flags & GROUND) != 0u;
//M:   let phase = u32(cam.up.w) & 3u;
//M:   // (Bit q: pixel (q & 1, q >> 1) of the quad is written; needs the lamp's answer.)
//M:   var written = 0u;
//M:   var need = 0u;
//M:   var rep = 4u;
//M:   var rep_s = Seen(false, false, 0.0, vec3f(0.0));
//M:   var rep_origin = vec3f(0.0);
//M:   var rep_d = vec3f(0.0);
//M:   var rep_px = vec2u(0u);
//M:   for (var q_raw = 0u; q_raw < 4u; q_raw++) {
//M:     let q = (q_raw + phase) & 3u;
//M:     let px = vec2u(x0 + (q & 1u), y0 + (q >> 1u));
//M:     if px.x >= cam.width || px.y >= y_end {
//M:       continue;
//M:     }
//M:     let g = gbuf[px.y * cam.width + px.x];
//M:     if (g.flags & UNFINISHED) != 0u {
//M:       continue;
//M:     }
//M:     written |= 1u << q;
//M:     if shadows && (g.inst >= 0 || has_ground) {
//M:       let d = pixel_dir(px);
//M:       if g.inst >= 0 || d.z < 0.0 {
//M:         let s = seen(g, d);
//M:         if s.hit && dot(s.n, l) > 0.0 && !(s.ground && faded(pixel_origin + d * s.t) >= 1.0) {
//M:           need |= 1u << q;
//M:           if rep == 4u || (rep_s.ground && !s.ground) {
//M:             rep = q;
//M:             rep_s = s;
//M:             rep_origin = pixel_origin;
//M:             rep_d = d;
//M:             rep_px = px;
//M:           }
//M:         }
//M:       }
//M:     }
//M:   }
//M:   var k = 2u;
//M:   if rep != 4u {
//M:     if has_ground && l.z < 0.0 {
//M:       k = 0u; // (a lamp below the floor lights nothing)
//M:     } else {
//M:       begin_work();
//M:       ray_from = rep_origin + rep_d * rep_s.t + rep_s.n * (lit.eps + 2.0 * held(rep_s.t)) + l * 1e-3;
//M:       let kept = slice_walk(ray_from, l, false);
//M:       let ri = rep_px.y * cam.width + rep_px.x;
//M:       // Fast root-AABB cull before loading temporal seeds or walking the TLAS:
//M:       // ~75% of floor quads point clear of the solid scene's root bounds and are immediately lit.
//M:       var miss_root = lit.solid == NONE || kept <= 0.0;
//M:       if !miss_root {
//M:         let root_span = node_span(cam.eye.xyz + ray_from, safe_inv(l), tlas_node(lit.solid));
//M:         miss_root = !span_meets(root_span, 0.0, kept);
//M:       }
//M:       if miss_root {
//M:         end_work(ri);
//M:         k = 1u;
//M:       } else {
//M:         seam = true;
//M:         unsure_from = 1e30;
//M:         band_from = 1e30;
//M:         defer_from = 1e30;
//M:         best = kept;
//M:         res = no_hit();
//P://M:         walk_first = -1;
//P://M:         if cam.right.w == 1.0 && lit.solid != NONE {
//P://M:           let raw = textureLoad(seeds, vec2i(rep_px), 0).x;
//P://M:           walk_first = i32(raw >> BLOCKER_SHIFT) - 1;
//P://M:         }
//QM:         // (Parked as the resting lamp's rays are: a box of a part drawn from its
//QM:         // formula waits for the march, its answer the quad's, never a pop on stop.)
//QM:         fslot = (rep_px.y - round.y0) * cam.width + rep_px.x;
//QM:         park_begin(false, false);
//M:         walk_scene(l, lit.solid, true);
//P://M:         walk_first = -1;
//QM:         if (f_n > 0u || f_full) && res.cell < 0 && !ran_out() {
//QM:           // Lit meanwhile (rounds that run out leave it so, never grey), and
//QM:           // the quad's pixels that want the answer kept in the slot.
//QM:           for (var q = 0u; q < 4u; q++) {
//QM:             if (written & (1u << q)) != 0u {
//QM:               let i = (y0 + (q >> 1u)) * cam.width + x0 + (q & 1u);
//QM:               gbuf[i].sun = select(2u, 1u, (need & (1u << q)) != 0u);
//QM:             }
//QM:           }
//QM:           fjob_set_quad(fslot, need);
//QM:           park(max(kept, 0.0), F_LAMP);
//QM:           end_work(ri);
//QM:           return;
//QM:         }
//M:         end_work(ri);
//M:         if ran_out() {
//M:           for (var q = 0u; q < 4u; q++) {
//M:             if (written & (1u << q)) != 0u {
//M:               let i = (y0 + (q >> 1u)) * cam.width + x0 + (q & 1u);
//M:               if (need & (1u << q)) == 0u {
//M:                 gbuf[i].sun = 2u;
//M:               } else if q != rep {
//M:                 leave_pixel(i);
//M:               }
//M:             }
//M:           }
//M:           return;
//M:         }
//M:         k = select(1u, 0u, res.cell >= 0);
//M:         if res.cell >= 0 && res.inst >= 0 && u32(res.inst) < BLOCKER_MAX {
//M:           k |= (u32(res.inst) + 1u) << BLOCKER_SHIFT;
//M:         }
//M:       }
//M:     }
//M:   }
//M:   for (var q = 0u; q < 4u; q++) {
//M:     if (written & (1u << q)) != 0u {
//M:       let i = (y0 + (q >> 1u)) * cam.width + x0 + (q & 1u);
//M:       gbuf[i].sun = select(2u, k, (need & (1u << q)) != 0u);
//M:     }
//M:   }
//M: }
