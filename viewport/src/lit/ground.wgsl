// The floor's ambient shade (web/src/ground.ts, lit/ground.rs): what stands on
// or hangs over the floor, as the floor sees it, kept in a small map of the
// floor (not a picture's pixels: it is the same from every eye, and made
// again only when a part moves). Two rays a texel that has anything over
// it, straight up from just under the floor and straight down from over the
// model. These find the lowest and highest surfaces, using the enclosing
// cells for formula parts. Store the interval (the slab) in units of the
// map's `half` to fit a half-float. `ground_gather` (lit/ground_ao.wgsl)
// turns nearby slabs into the fraction of studio light they block.
// The shade (shade.wgsl `//G:`) dims the floor by that fraction.

// The map: a square of the floor, `half` each way from `centre` (mm).
struct Ground {
  centre: vec2f,
  half: f32,
  floor: f32,
//CACHE:   reuse: f32,
}
@group(0) @binding(33) var<uniform> ground_map: Ground;
@group(0) @binding(31) var ground_slab: texture_storage_2d<rgba16float, write>;

// Nothing over a texel: its slab's low side (lit/ground_ao.wgsl `NONE`).
const GROUND_NONE: f32 = 1000.0;

// Web playback: a complete ray that missed or hit a stationary body also
// gives the nearest hit among just the stationary bodies. Keep that distance
// (negative for a miss, zero to walk everything), and the ceiling it used.
// A nearer moving hit leaves any known stationary answer intact.
//CACHE: struct GroundHits { up: f32, down: f32, ceiling: f32 }
//CACHE: @group(0) @binding(34) var<storage, read_write> ground_hits: array<GroundHits>;
//CACHE: var<private> ground_reuse: bool;
//CACHE: var<private> stationary: f32;

// How far along the ray from `o` (the world's, mm) the first solid surface
// is, within `reach`; below zero: none.
fn ground_ray(o: vec3f, dir: vec3f, far: f32) -> f32 {
  begin_work();
  ray_from = o - cam.eye.xyz;
  seam = true;
  unsure_from = 1e30;
  band_from = 1e30;
  defer_from = 1e30;
  // (Cut: only what is in the half kept shades the floor.)
  best = min(slice_walk(ray_from, dir, false), far);
//CACHE:   ground_reuse = stationary != 0.0;
//CACHE:   if stationary > 0.0 { best = min(best, stationary); }
  res = no_hit();
  walk_scene(dir, lit.solid, false);
//CACHE:   if res.cell < 0 {
//CACHE:     if !ground_reuse { stationary = -1.0; }
//CACHE:     return stationary;
//CACHE:   }
//CACHE:   if insts[u32(res.inst)].lo.w == 0.0 { stationary = res.t; }
  return select(-1.0, res.t, res.cell >= 0);
}

@compute @workgroup_size(8, 8)
fn ground_cast(@builtin(global_invocation_id) id: vec3u, @builtin(local_invocation_index) lane: u32, @builtin(workgroup_id) wg: vec3u) {
  begin_group(lane, wg.x + 65536u * wg.y);
  let n = textureDimensions(ground_slab);
  if id.x < n.x && id.y < n.y {
    var slab = vec2f(GROUND_NONE, 0.0);
    var outside = vec2f(0.0);
//CACHE:     let index = id.x + n.x * id.y;
//CACHE:     let cache = arrayLength(&ground_hits) >= n.x * n.y;
//CACHE:     var next: GroundHits;
    if lit.solid != NONE {
      let root = tlas_node(lit.solid);
      let xy = ground_map.centre + ((vec2f(id.xy) + 0.5) / vec2f(n) * 2.0 - 1.0) * ground_map.half;
      // (Off the floor's own plane: a part standing on it has a face there.)
      let lift = 0.01 + 100.0 * lit.eps;
      let tall = root.hi.z - ground_map.floor + 2.0 * lift;
      if all(xy >= root.lo.xy) && all(xy <= root.hi.xy) && tall > 0.0 {
//CACHE:         var last: GroundHits;
//CACHE:         if cache && ground_map.reuse != 0.0 { last = ground_hits[index]; }
//CACHE:         let same = last.ceiling == root.hi.z;
//CACHE:         // The way up starts at the floor even when the ceiling moves.
//CACHE:         // Keep a hit still within reach. A miss needs the same reach.
//CACHE:         let within = last.up > 0.0 && last.up < tall;
//CACHE:         stationary = select(0.0, last.up, same || within);
        let up = ground_ray(vec3f(xy, ground_map.floor - lift), vec3f(0.0, 0.0, 1.0), tall);
//CACHE:         next = GroundHits(stationary, 0.0, root.hi.z);
        if up >= 0.0 {
//CACHE:           stationary = select(0.0, last.down, same);
          let down = ground_ray(vec3f(xy, root.hi.z + lift), vec3f(0.0, 0.0, -1.0), tall);
//CACHE:           next.down = stationary;
          // (The way down missed what the way up met, a sheet edge-on: a slab of no height.)
          let low = max(up - lift, 0.0);
          let top = select(low, max(tall - down - lift, low), down >= 0.0);
          slab = vec2f(low, top) / ground_map.half;
        }
      } else {
        // Which side of the solid bounds this empty texel lies on, per axis.
        outside = select(vec2f(0.0), vec2f(1.0), xy > root.hi.xy) - select(vec2f(0.0), vec2f(1.0), xy < root.lo.xy);
      }
    }
//CACHE:     if cache { ground_hits[index] = next; }
    textureStore(ground_slab, vec2i(id.xy), vec4f(slab, outside));
  }
  end_group();
}
