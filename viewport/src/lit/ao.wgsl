// Short rays off the surfaces of a resting picture. Run after the lamp's
// resolves and before shade, over the same pixels. The lamp has already
// reset the high bits of gbuf[i].sun for these pixels.

const AO_WORK: u32 = 48u;
// Between native AO dispatches only, in G.flags. No per-pixel queue.
const AO_RETRY: u32 = 16u;

fn ao_hash(x: u32) -> u32 {
  var h = (x ^ (x >> 16u)) * 0x7feb352du;
  h = (h ^ (h >> 15u)) * 0x846ca68bu;
  return h ^ (h >> 16u);
}

// Cosine-weighted hemisphere, with a per-pixel rotation of a progressive
// low-discrepancy sequence. The 16 directions cover the hemisphere even
// where neighbouring pixels get very different rotations. A moving picture
// (sample 0) steps along the sequence a frame (`cam.up.w`: web/src/renderer.ts),
// so its one ray a quad does not hold a direction still.
fn ao_dir(n: vec3f, px: vec2u) -> vec3f {
  let hash = ao_hash(px.x * 0x9e3779b9u + px.y * 0x85ebca6bu);
  let rotation = vec2f(f32(hash & 65535u), f32(hash >> 16u)) / 65536.0;
  let seq = select(lit.sample, u32(cam.up.w), lit.sample == 0u);
  let uv = fract(rotation + f32(seq) * vec2f(0.754877666, 0.569840296));
  let angle = 6.2831853 * uv.y;
  let r = sqrt(uv.x);
  let b = normalize(cross(select(vec3f(0, 0, 1), vec3f(1, 0, 0), abs(n.z) > 0.99), n));
  return n * sqrt(1.0 - uv.x) + r * (b * cos(angle) + cross(n, b) * sin(angle));
}

@compute @workgroup_size(8, GROUP_SIZE / 8u)
fn ao(@builtin(global_invocation_id) id: vec3u, @builtin(local_invocation_index) lane: u32) {
  let px = pixel_of(id);
  if px.x == NONE || lit.solid == NONE {
    return;
  }
  let i = px.y * cam.width + px.x;
//RETRY:   if (gbuf[i].flags & AO_RETRY) == 0u { return; }
//RETRY:   gbuf[i].flags &= ~AO_RETRY;
  let g = gbuf[i];
  if (g.flags & (UNFINISHED | UNSURE)) != 0u {
    return;
  }
  let d = pixel_dir(px);
  let s = seen(g, d);
  // Leave uncertain lamp answers in their original form for the final
  // uncertainty tally, which also runs for moving pictures.
  if !s.hit || (g.sun & LAMP_MASK) > 2u {
    return;
  }
  let k = ao_cast(d, s, px, lane);
//AO:   if halt == DEFER {
//AO:     gbuf[i].flags |= AO_RETRY;
//AO:     return;
//AO:   }
  if k != 0u {
    gbuf[i].sun = g.sun | (k << AO_SHIFT);
  }
}

// How much the short ray off surface `s` (seen along `d` from pixel `px`)
// darkens it, 0 to 255: 0 where no ray is cast or it meets nothing.
fn ao_cast(d: vec3f, s: Seen, px: vec2u, lane: u32) -> u32 {
  // light() sets eps to 2e-5 of the scene radius. Use 5% of the
  // diagonal and the same precision-aware surface lift as the lamp.
  let reach = 5000.0 * lit.eps;
  let lift = lit.eps + 2.0 * held(s.t);
  if !(reach > lift) {
    return 0u;
  }
  let p = pixel_origin + d * s.t;
//G:   // (The floor's shade is its map's, shade.wgsl `ground_shade_at`: no short rays off it.)
//G:   if s.ground {
//G:     return 0u;
//G:   }
  if s.ground {
    let root = tlas_node(lit.solid);
    let world = cam.eye.xyz + p;
    // Floor pixels farther than the radius from the solids cannot see any.
    if any(world < root.lo - reach) || any(world > root.hi + reach) || faded(p) >= 1.0 {
      return 0u;
    }
  }
  let direction = ao_dir(s.n, px);
  ray_from = p + s.n * lift;
  f_lane = lane;
  spent = 0u;
  budget = AO_WORK;
  // (Cut: only what is in the half kept darkens it.)
  let kept = slice_walk(ray_from, direction, true);
  if kept < 0.0 {
    return 0u;
  }
  best = min(reach, kept);
  res = no_hit();
  unsure_from = 1e30;
  defer_from = 1e30;
  var walk: Leaves;
  leaves_from(&walk, lit.solid, direction);
  let walk_o = cam.eye.xyz + ray_from;
  loop {
    let ii = next_leaf(&walk, walk_o, clip_t, best, 0.0);
    if ii == -2 {
      return 0u;
    }
    if ii < 0 {
      break;
    }
    instance(u32(ii), direction);
    if halt != 0u {
      return 0u;
    }
  }
  if res.cell < 0 {
    return 0u;
  }
  let weight = 1.0 - smoothstep(0.0, reach, res.t);
  return u32(255.0 * weight + 0.5);
}
//M: // A moving picture's: one short ray a 2x2 quad, off its first solid
//M: // surface the lamp has answered (else its first floor), taken from a corner
//M: // that turns each frame (`cam.up.w`, as `lamp_quad`), its darkening given to
//M: // each pixel of the quad on the same surface (as solid, facing within 41
//M: // degrees, as far within 3%), and none to the others: none across an outline.
//M: @compute @workgroup_size(8, 8)
//M: fn ao_half(@builtin(global_invocation_id) id: vec3u, @builtin(local_invocation_index) lane: u32) {
//M:   let x0 = id.x * 2u;
//M:   let y0 = round.y0 + id.y * 2u;
//M:   let y_end = min(round.y0 + round.rows, cam.height);
//M:   if x0 >= cam.width || y0 >= y_end || lit.solid == NONE {
//M:     return;
//M:   }
//M:   var ok = array<bool, 4>(false, false, false, false);
//M:   var seens: array<Seen, 4>;
//M:   var rep = 4u;
//M:   let phase = u32(cam.up.w) & 3u;
//M:   for (var q_raw = 0u; q_raw < 4u; q_raw++) {
//M:     let q = (q_raw + phase) & 3u;
//M:     let px = vec2u(x0 + (q & 1u), y0 + (q >> 1u));
//M:     if px.x >= cam.width || px.y >= y_end {
//M:       continue;
//M:     }
//M:     let g = gbuf[px.y * cam.width + px.x];
//M:     if (g.flags & (UNFINISHED | UNSURE)) != 0u || (g.sun & LAMP_MASK) > 2u {
//M:       continue;
//M:     }
//M:     let s = seen(g, pixel_dir(px));
//M:     if !s.hit {
//M:       continue;
//M:     }
//M:     ok[q] = true;
//M:     seens[q] = s;
//M:     if rep == 4u || (seens[rep].ground && !s.ground) {
//M:       rep = q;
//M:     }
//M:   }
//M:   if rep == 4u {
//M:     return;
//M:   }
//M:   let r = seens[rep];
//M:   let rpx = vec2u(x0 + (rep & 1u), y0 + (rep >> 1u));
//M:   let k = ao_cast(pixel_dir(rpx), r, rpx, lane);
//M:   if k == 0u {
//M:     return;
//M:   }
//M:   for (var q = 0u; q < 4u; q++) {
//M:     let s = seens[q];
//M:     if ok[q] && s.ground == r.ground && (s.ground || (dot(s.n, r.n) >= 0.75 && abs(s.t - r.t) <= max(0.03 * r.t, 2.0))) {
//M:       let i = (y0 + (q >> 1u)) * cam.width + x0 + (q & 1u);
//M:       gbuf[i].sun = gbuf[i].sun | (k << AO_SHIFT);
//M:     }
//M:   }
//M: }
