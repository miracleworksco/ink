// Edge-aware workgroup-tiled bilateral filter for short-range AO.
// Rest frames run a 2-pass separable A-Trous filter (step 1 into `scratch`,
// step 2 back into `gbuf`, smoothing 1-sample stochastic AO over a 9x9 radius
// while preserving sharp normal/depth/solid-ground creases). Moving frames run
// a single-pass separable 3x3 filter at step 2 (`filter_fast`) directly in
// shared memory with zero `scratch` traffic: its taps fall in three different
// 2x2 quads each way, so it smooths across the quads' one ray each (lit/ao.wgsl
// `ao_half`). Empty tiles (all AO == 0: sky, the floor, open faces) early-out
// after loading their AO alone, never reading the surfaces' depth and normals
// (`gbuf[2i]`), nor doing any math or `gbuf` write.

struct AoFilterUniform {
  width: u32,
  height: u32,
  pad0: u32,
  pad1: u32,
}

@group(0) @binding(0) var<uniform> af: AoFilterUniform;
// A pixel's G (8 words) as two 16-byte loads: gbuf[2i] = (t, nx, ny, nz),
// gbuf[2i + 1] = (inst, look, flags, sun).
@group(0) @binding(1) var<storage, read_write> gbuf: array<vec4u>;
@group(0) @binding(2) var<storage, read_write> scratch: array<f32>;

const UNFINISHED: u32 = 4u;
const UNSURE: u32 = 8u;

// Encoded surface in shared memory:
//   x < 0.0 : out-of-bounds, unfinished, or unsure (zero edge weight)
//   x == 0.0: ground / sky (inst < 0); yzw unused
//   x > 0.0 : solid surface with depth x and unit normal yzw
fn tile_edge_weight(cg: vec4f, inv_dt: f32, qg: vec4f) -> f32 {
  if qg.x < 0.0 {
    return 0.0;
  }
  let c_solid = cg.x > 0.0;
  let q_solid = qg.x > 0.0;
  if q_solid != c_solid {
    return 0.0;
  }
  if !c_solid {
    // Ground plane: all ground pixels share normal (0,0,1).
    return 1.0;
  }
  let nd = max(dot(cg.yzw, qg.yzw), 0.0);
  if nd < 0.72 {
    return 0.0;
  }
  // (nd^16 in four squarings, not a pow's log and exp.)
  let n2 = nd * nd;
  let n4 = n2 * n2;
  let n8 = n4 * n4;
  let dt = (qg.x - cg.x) * inv_dt;
  return (n8 * n8) * exp(-dt * dt);
}

// A pixel's surface from its second row `b` alone: none (x < 0), the floor or sky (x == 0),
// or a solid's to read (x > 0, `load_geo`).
fn geo_kind(b: vec4u) -> vec4f {
  if (b.z & (UNFINISHED | UNSURE)) != 0u {
    return vec4f(-1.0, 0.0, 0.0, 0.0);
  }
  if bitcast<i32>(b.x) < 0 {
    return vec4f(0.0, 0.0, 0.0, 1.0);
  }
  return vec4f(1.0, 0.0, 0.0, 0.0);
}

// A solid's depth and normal (`gbuf[2i]`), where `kind` (`geo_kind`) says it shows one.
fn load_geo(q_idx: u32, kind: vec4f) -> vec4f {
  if kind.x <= 0.0 {
    return kind;
  }
  let a = bitcast<vec4f>(gbuf[2u * q_idx]);
  return vec4f(max(a.x, 1e-6), a.yzw);
}

// --- The 16x8 tile + 2px halo = 20x12 (5.4 KB) read from `gbuf`: rest pass 1, and the moving pass ---
var<workgroup> s1_geo: array<vec4f, 240>;
var<workgroup> s1_ao: array<f32, 240>;
var<workgroup> s1_h: array<f32, 192>;
var<workgroup> s1_any: atomic<u32>;
var<workgroup> s1_flag: u32;

// Workgroup `wg`'s tile, its AO and surfaces, into `s1_ao` and `s1_geo`: whether any of it has AO.
fn load_tile20(wg: vec3u, lane: u32) -> u32 {
  if lane == 0u {
    atomicStore(&s1_any, 0u);
  }
  workgroupBarrier();

  let w_i = i32(af.width);
  let h_i = i32(af.height);
  let bx = i32(wg.x) * 16 - 2;
  let by = i32(wg.y) * 8 - 2;

  for (var k = lane; k < 240u; k += 128u) {
    let gx = bx + i32(k % 20u);
    let gy = by + i32(k / 20u);
    if gx < 0 || gy < 0 || gx >= w_i || gy >= h_i {
      s1_geo[k] = vec4f(-1.0, 0.0, 0.0, 0.0);
      s1_ao[k] = 0.0;
    } else {
      let q_idx = u32(gy) * af.width + u32(gx);
      let b = gbuf[2u * q_idx + 1u];
      let ao_u = (b.w >> 8u) & 255u;
      s1_ao[k] = f32(ao_u);
      if ao_u != 0u {
        atomicStore(&s1_any, 1u);
      }
      s1_geo[k] = geo_kind(b);
    }
  }
  workgroupBarrier();
  if lane == 0u {
    s1_flag = atomicLoad(&s1_any);
  }
  let any_ao = workgroupUniformLoad(&s1_flag);
  if any_ao == 0u {
    return 0u;
  }
  // (Some AO in the tile: its solids' depths and normals, each by the lane that kinded it.)
  for (var k = lane; k < 240u; k += 128u) {
    let gx = bx + i32(k % 20u);
    let gy = by + i32(k / 20u);
    if gx >= 0 && gy >= 0 && gx < w_i && gy < h_i {
      s1_geo[k] = load_geo(u32(gy) * af.width + u32(gx), s1_geo[k]);
    }
  }
  workgroupBarrier();
  return any_ao;
}

// --- Rest pass 1: step=1 separable 5x5 into `scratch` ---
@compute @workgroup_size(16, 8)
fn filter_to_scratch(
  @builtin(workgroup_id) wg: vec3u,
  @builtin(local_invocation_id) lid: vec3u,
  @builtin(local_invocation_index) lane: u32,
) {
  let any_ao = load_tile20(wg, lane);

  let px = wg.x * 16u + lid.x;
  let py = wg.y * 8u + lid.y;
  let in_bounds = px < af.width && py < af.height;

  if any_ao == 0u {
    if in_bounds {
      scratch[py * af.width + px] = 0.0;
    }
    return;
  }

  // Horizontal 5-tap (step=1) for all 16x12 = 192 interior-X rows.
  for (var k = lane; k < 192u; k += 128u) {
    let hx = k & 15u;
    let hy = k >> 4u;
    let ck = hy * 20u + (hx + 2u);
    let cg = s1_geo[ck];
    if cg.x < 0.0 {
      s1_h[k] = s1_ao[ck];
    } else {
      let inv_dt = 1.0 / max(0.025 * cg.x, 1.5);
      var sum = s1_ao[ck] * 0.375;
      var wsum = 0.375;
      let w_m2 = 0.0625 * tile_edge_weight(cg, inv_dt, s1_geo[ck - 2u]);
      let w_m1 = 0.25 * tile_edge_weight(cg, inv_dt, s1_geo[ck - 1u]);
      let w_p1 = 0.25 * tile_edge_weight(cg, inv_dt, s1_geo[ck + 1u]);
      let w_p2 = 0.0625 * tile_edge_weight(cg, inv_dt, s1_geo[ck + 2u]);
      sum += s1_ao[ck - 2u] * w_m2 + s1_ao[ck - 1u] * w_m1 + s1_ao[ck + 1u] * w_p1 + s1_ao[ck + 2u] * w_p2;
      wsum += w_m2 + w_m1 + w_p1 + w_p2;
      s1_h[k] = sum / wsum;
    }
  }
  workgroupBarrier();

  if !in_bounds {
    return;
  }
  let idx = py * af.width + px;
  let ck = (lid.y + 2u) * 20u + (lid.x + 2u);
  let cg = s1_geo[ck];
  let sun = gbuf[2u * idx + 1u].w;
  if cg.x < 0.0 || (sun & 255u) > 2u {
    scratch[idx] = s1_ao[ck];
    return;
  }
  let hk = (lid.y + 2u) * 16u + lid.x;
  let inv_dt = 1.0 / max(0.025 * cg.x, 1.5);
  var sum = s1_h[hk] * 0.375;
  var wsum = 0.375;
  let w_m2 = 0.0625 * tile_edge_weight(cg, inv_dt, s1_geo[ck - 40u]);
  let w_m1 = 0.25 * tile_edge_weight(cg, inv_dt, s1_geo[ck - 20u]);
  let w_p1 = 0.25 * tile_edge_weight(cg, inv_dt, s1_geo[ck + 20u]);
  let w_p2 = 0.0625 * tile_edge_weight(cg, inv_dt, s1_geo[ck + 40u]);
  sum += s1_h[hk - 32u] * w_m2 + s1_h[hk - 16u] * w_m1 + s1_h[hk + 16u] * w_p1 + s1_h[hk + 32u] * w_p2;
  wsum += w_m2 + w_m1 + w_p1 + w_p2;
  scratch[idx] = sum / wsum;
}

// --- Rest pass 2: step=2 separable 5x5 (16x8 tile + 4px halo = 24x16, 8.5 KB) ---
var<workgroup> s2_geo: array<vec4f, 384>;
var<workgroup> s2_ao: array<f32, 384>;
var<workgroup> s2_h: array<f32, 256>;
var<workgroup> s2_any: atomic<u32>;
var<workgroup> s2_flag: u32;

@compute @workgroup_size(16, 8)
fn filter_to_gbuf(
  @builtin(workgroup_id) wg: vec3u,
  @builtin(local_invocation_id) lid: vec3u,
  @builtin(local_invocation_index) lane: u32,
) {
  if lane == 0u {
    atomicStore(&s2_any, 0u);
  }
  workgroupBarrier();

  let w_i = i32(af.width);
  let h_i = i32(af.height);
  let bx = i32(wg.x) * 16 - 4;
  let by = i32(wg.y) * 8 - 4;

  for (var k = lane; k < 384u; k += 128u) {
    let gx = bx + i32(k % 24u);
    let gy = by + i32(k / 24u);
    if gx < 0 || gy < 0 || gx >= w_i || gy >= h_i {
      s2_geo[k] = vec4f(-1.0, 0.0, 0.0, 0.0);
      s2_ao[k] = 0.0;
    } else {
      let ao = scratch[u32(gy) * af.width + u32(gx)];
      s2_ao[k] = ao;
      if ao > 0.0 {
        atomicStore(&s2_any, 1u);
      }
    }
  }
  workgroupBarrier();
  if lane == 0u {
    s2_flag = atomicLoad(&s2_any);
  }
  // (No AO in the tile: its surfaces never read.)
  if workgroupUniformLoad(&s2_flag) == 0u {
    return;
  }
  for (var k = lane; k < 384u; k += 128u) {
    let gx = bx + i32(k % 24u);
    let gy = by + i32(k / 24u);
    if gx >= 0 && gy >= 0 && gx < w_i && gy < h_i {
      let q_idx = u32(gy) * af.width + u32(gx);
      s2_geo[k] = load_geo(q_idx, geo_kind(gbuf[2u * q_idx + 1u]));
    }
  }
  workgroupBarrier();

  // Horizontal 5-tap (step=2) for all 16x16 = 256 interior-X rows.
  for (var k = lane; k < 256u; k += 128u) {
    let hx = k & 15u;
    let hy = k >> 4u;
    let ck = hy * 24u + (hx + 4u);
    let cg = s2_geo[ck];
    if cg.x < 0.0 {
      s2_h[k] = s2_ao[ck];
    } else {
      let inv_dt = 1.0 / max(0.025 * cg.x, 1.5);
      var sum = s2_ao[ck] * 0.375;
      var wsum = 0.375;
      let w_m2 = 0.0625 * tile_edge_weight(cg, inv_dt, s2_geo[ck - 4u]);
      let w_m1 = 0.25 * tile_edge_weight(cg, inv_dt, s2_geo[ck - 2u]);
      let w_p1 = 0.25 * tile_edge_weight(cg, inv_dt, s2_geo[ck + 2u]);
      let w_p2 = 0.0625 * tile_edge_weight(cg, inv_dt, s2_geo[ck + 4u]);
      sum += s2_ao[ck - 4u] * w_m2 + s2_ao[ck - 2u] * w_m1 + s2_ao[ck + 2u] * w_p1 + s2_ao[ck + 4u] * w_p2;
      wsum += w_m2 + w_m1 + w_p1 + w_p2;
      s2_h[k] = sum / wsum;
    }
  }
  workgroupBarrier();

  let px = wg.x * 16u + lid.x;
  let py = wg.y * 8u + lid.y;
  if px >= af.width || py >= af.height {
    return;
  }
  let ck = (lid.y + 4u) * 24u + (lid.x + 4u);
  let cg = s2_geo[ck];
  if cg.x < 0.0 {
    return;
  }
  let idx = py * af.width + px;
  let sun = gbuf[2u * idx + 1u].w;
  if (sun & 255u) > 2u {
    return;
  }
  let hk = (lid.y + 4u) * 16u + lid.x;
  let inv_dt = 1.0 / max(0.025 * cg.x, 1.5);
  var sum = s2_h[hk] * 0.375;
  var wsum = 0.375;
  let w_m2 = 0.0625 * tile_edge_weight(cg, inv_dt, s2_geo[ck - 96u]);
  let w_m1 = 0.25 * tile_edge_weight(cg, inv_dt, s2_geo[ck - 48u]);
  let w_p1 = 0.25 * tile_edge_weight(cg, inv_dt, s2_geo[ck + 48u]);
  let w_p2 = 0.0625 * tile_edge_weight(cg, inv_dt, s2_geo[ck + 96u]);
  sum += s2_h[hk - 64u] * w_m2 + s2_h[hk - 32u] * w_m1 + s2_h[hk + 32u] * w_p1 + s2_h[hk + 64u] * w_p2;
  wsum += w_m2 + w_m1 + w_p1 + w_p2;
  let ao_byte = u32(clamp(round(sum / wsum), 0.0, 255.0));
  if ao_byte != ((sun >> 8u) & 255u) {
    gbuf[2u * idx + 1u].w = (sun & 0xffff00ffu) | (ao_byte << 8u);
  }
}

// --- Moving single-pass: step=2 separable 3x3 (taps 2 px apart, in the same 20x12 tile) ---
@compute @workgroup_size(16, 8)
fn filter_fast(
  @builtin(workgroup_id) wg: vec3u,
  @builtin(local_invocation_id) lid: vec3u,
  @builtin(local_invocation_index) lane: u32,
) {
  if load_tile20(wg, lane) == 0u {
    return;
  }

  // Horizontal 3-tap (1/4, 1/2, 1/4) at step 2 for all 16x12 = 192 interior-X rows.
  for (var k = lane; k < 192u; k += 128u) {
    let hx = k & 15u;
    let hy = k >> 4u;
    let ck = hy * 20u + (hx + 2u);
    let cg = s1_geo[ck];
    if cg.x < 0.0 {
      s1_h[k] = s1_ao[ck];
    } else {
      let inv_dt = 1.0 / max(0.025 * cg.x, 1.5);
      let wl = 0.25 * tile_edge_weight(cg, inv_dt, s1_geo[ck - 2u]);
      let wr = 0.25 * tile_edge_weight(cg, inv_dt, s1_geo[ck + 2u]);
      s1_h[k] = (s1_ao[ck] * 0.5 + s1_ao[ck - 2u] * wl + s1_ao[ck + 2u] * wr) / (0.5 + wl + wr);
    }
  }
  workgroupBarrier();

  let px = wg.x * 16u + lid.x;
  let py = wg.y * 8u + lid.y;
  if px >= af.width || py >= af.height {
    return;
  }
  let ck = (lid.y + 2u) * 20u + (lid.x + 2u);
  let cg = s1_geo[ck];
  if cg.x < 0.0 {
    return;
  }
  let idx = py * af.width + px;
  let sun = gbuf[2u * idx + 1u].w;
  if (sun & 255u) > 2u {
    return;
  }
  let hk = (lid.y + 2u) * 16u + lid.x;
  let inv_dt = 1.0 / max(0.025 * cg.x, 1.5);
  let wu = 0.25 * tile_edge_weight(cg, inv_dt, s1_geo[ck - 40u]);
  let wd = 0.25 * tile_edge_weight(cg, inv_dt, s1_geo[ck + 40u]);
  let filtered = (s1_h[hk] * 0.5 + s1_h[hk - 32u] * wu + s1_h[hk + 32u] * wd) / (0.5 + wu + wd);
  let ao_byte = u32(clamp(round(filtered), 0.0, 255.0));
  if ao_byte != ((sun >> 8u) & 255u) {
    gbuf[2u * idx + 1u].w = (sun & 0xffff00ffu) | (ao_byte << 8u);
  }
}
