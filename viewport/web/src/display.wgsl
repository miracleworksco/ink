// WebGPU display composite + Temporal Super-Resolution (TAA) during motion:
// compute pass writes ping-pong rgba8unorm history (a moving picture's dithered a level,
// so 8 bits never stall on a smooth gradient; its alpha the samples it holds, `MAX_ACCUM`,
// never shown: blit.wgsl) and, where a selection or arrows are drawn
// over it (FLAG_WRITE_OUT), a full-resolution rgba8unorm output texture (0 storage writes
// in fragment!), followed by a trivial 0-storage-buffer blit of whichever it wrote last.

struct DisplayUniform {
  src_size: vec2u,
  dst_size: vec2u,
  selected_inst: i32,
  flags: u32,       // bit 0: taa_active, bit 1: has_history, bit 2: has_floor, bit 3: redisplay_only, bit 4: has_selection, bit 5: rigid_motion
  hist_w: u32,      // width of the active history region (= dst_size.x)
  hist_h: u32,      // height of the active history region (= dst_size.y)
  curr_r: vec4f,    // xyz = current right, w = aspect * lens_scale
  curr_u: vec4f,    // xyz = current up,    w = lens_scale
  curr_f: vec4f,    // xyz = current unjittered fwd, w = floor_z
  eye_delta: vec4f, // xyz = curr_eye - prev_eye (computed in f64 on CPU), w = scene_eps
  prev_r: vec4f,    // xyz = prev right, w = prev_aspect * prev_lens_scale
  prev_u: vec4f,    // xyz = prev up,    w = prev_lens_scale
  prev_f: vec4f,    // xyz = prev unjittered fwd, w = curr_eye.z
  jitter_uv: vec4f, // xy = curr jitter in src px, zw = active history UV scale (dstW/texW, dstH/texH)
  sum_at: u32,      // where a moving picture's shade put each pixel's `hit_of` (FLAG_FAST_META)
  pad0: u32,
  pad1: u32,
  pad2: u32,
}

@group(0) @binding(0) var<uniform> disp: DisplayUniform;
@group(0) @binding(1) var<storage, read> image_buf: array<u32>;
@group(0) @binding(2) var<storage, read> gbuf: array<u32>;
@group(0) @binding(3) var<storage, read> veil: array<u32>;
// What surface each history texel holds, 4 bytes (`pack_meta`): read from the history, written for the next.
@group(0) @binding(4) var prev_meta: texture_2d<u32>;
@group(0) @binding(5) var curr_meta: texture_storage_2d<r32uint, write>;
@group(0) @binding(6) var prev_hist: texture_2d<f32>;
@group(0) @binding(7) var curr_hist: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(8) var out_tex: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(9) var<storage, read> selected_bits: array<u32>;
// Per instance, three rows `[M | t]` taking a point it shows now (relative to the eye now) to
// where it was in the history (relative to the eye then), worked in f64 on the CPU
// (nav.ts `rigidMotion`); `|t.x| > 1e30`: it does not move rigidly. Read only with FLAG_RIGID_MOTION.
@group(0) @binding(10) var<storage, read> motion: array<vec4f>;
// The history's own bilinear filter, where all four texels of a footprint are the surface's.
@group(0) @binding(11) var hist_samp: sampler;

const UNFINISHED: u32 = 4u;
const UNSURE_HIT: i32 = 1 << 30;
const VEIL_EXIT: i32 = 1 << 29;
const VEIL_FLAGS: i32 = UNSURE_HIT | VEIL_EXIT;
const FLAG_TAA: u32 = 1u;
const FLAG_HAS_HIST: u32 = 2u;
const FLAG_HAS_FLOOR: u32 = 4u;
const FLAG_REDISPLAY: u32 = 8u;
const FLAG_HAS_SEL: u32 = 16u;
const FLAG_RIGID_MOTION: u32 = 32u;
// The shade wrote each pixel's `hit_of` at `sum_at` (lit/shade.wgsl `//W:`, sample 0).
const FLAG_FAST_META: u32 = 64u;
// Something is drawn over the picture (a selection, arrows), or it is read back: `out_tex` is written.
const FLAG_WRITE_OUT: u32 = 128u;
// Native HiDPI/5K tile write: copies interior `(pad1.x, pad1.y) + id` from `image_buf` directly
// into `(pad0.x, pad0.y) + id` of `out_tex` without touching moving TAA history.
const FLAG_TILE_WRITE: u32 = 256u;
// The low half of the instance word holds instance + 1. The next frame uses the high half.
const FLAG_PACKED_HITS: u32 = 512u;
const INST_FLOOR: i32 = -2;
// An image word's alpha where the ray ran out of rounds before its answer (lit/shade.wgsl): its colour is of what was
// found behind. Not a surface to blend or keep: shown only where there is no earlier picture of the place.
const STAND_IN: u32 = 1u;

fn clamped(p: vec2i) -> u32 {
  let q = clamp(p, vec2i(0), vec2i(i32(disp.src_size.x) - 1, i32(disp.src_size.y) - 1));
  return u32(q.y) * disp.src_size.x + u32(q.x);
}

fn decode_rgb(c: u32) -> vec3f {
  return vec3f(f32(c & 255u), f32((c >> 8u) & 255u), f32((c >> 16u) & 255u)) / 255.0;
}

// What is shown of a place no ray and no earlier picture has an answer for: what lies behind it.
fn stand_in(p: vec2i) -> vec3f {
  return decode_rgb(image_buf[clamped(p)]);
}

fn sample_img_fill(p: vec2i) -> vec4f {
  var sum = vec3f(0.0);
  var cnt = 0.0;
  let c0 = image_buf[clamped(p + vec2i(-1, 0))];
  if (c0 >> 24u) > STAND_IN { sum += decode_rgb(c0); cnt += 1.0; }
  let c1 = image_buf[clamped(p + vec2i(1, 0))];
  if (c1 >> 24u) > STAND_IN { sum += decode_rgb(c1); cnt += 1.0; }
  let c2 = image_buf[clamped(p + vec2i(0, -1))];
  if (c2 >> 24u) > STAND_IN { sum += decode_rgb(c2); cnt += 1.0; }
  let c3 = image_buf[clamped(p + vec2i(0, 1))];
  if (c3 >> 24u) > STAND_IN { sum += decode_rgb(c3); cnt += 1.0; }
  if cnt > 0.0 {
    return vec4f(sum / cnt, 1.0);
  }
  let d0 = image_buf[clamped(p + vec2i(-1, -1))];
  if (d0 >> 24u) > STAND_IN { sum += decode_rgb(d0); cnt += 1.0; }
  let d1 = image_buf[clamped(p + vec2i(1, -1))];
  if (d1 >> 24u) > STAND_IN { sum += decode_rgb(d1); cnt += 1.0; }
  let d2 = image_buf[clamped(p + vec2i(-1, 1))];
  if (d2 >> 24u) > STAND_IN { sum += decode_rgb(d2); cnt += 1.0; }
  let d3 = image_buf[clamped(p + vec2i(1, 1))];
  if (d3 >> 24u) > STAND_IN { sum += decode_rgb(d3); cnt += 1.0; }
  if cnt > 0.0 {
    return vec4f(sum / cnt, 1.0);
  }
  return vec4f(0.0, 0.0, 0.0, 0.0);
}

// (An unfinished pixel's colour has alpha `STAND_IN` at most: lit/shade.wgsl.
// Never decode stale RGB bytes from image_buf when alpha is 0 because movingScale changes
// image_buf's row stride across frames, turning stale reads into horizontal stripes or ghosts.)
fn sample_img_valid(p: vec2i) -> vec4f {
  let c = image_buf[clamped(p)];
  if (c >> 24u) > STAND_IN {
    return vec4f(decode_rgb(c), 1.0);
  }
  return sample_img_fill(p);
}

// Lightweight cross-tap color read for variance clipping (falls back to valid footprint RGB).
fn sample_img_fast(p: vec2i, fallback: vec3f) -> vec3f {
  let c = image_buf[clamped(p)];
  return select(fallback, decode_rgb(c), (c >> 24u) > STAND_IN);
}

// (A clear body's front face keys a pixel's history only where nothing solid shows through
// it, or it hides most of what does: a solid behind clear glass keeps its own parallax.
// lit/shade.wgsl `src_meta`, as written for FLAG_FAST_META.)
const VEIL_KEY_TINT: f32 = 0.5;

fn hit_of(p: vec2i) -> vec2u {
  let i = clamped(p);
  if (disp.flags & FLAG_FAST_META) != 0u {
    return hit_fast(p);
  }
  let flags = gbuf[8u * i + 6u];
  if (flags & UNFINISHED) != 0u {
    return vec2u(bitcast<u32>(1e30), bitcast<u32>(-1));
  }
  var t = bitcast<f32>(gbuf[8u * i]);
  var inst = bitcast<i32>(gbuf[8u * i + 4u]);
  if (flags & 1u) != 0u {
    let vt = bitcast<f32>(veil[8u * i + 3u]);
    let vinst_raw = bitcast<i32>(veil[8u * i + 7u]);
    let tint = bitcast<vec3f>(vec3u(veil[8u * i + 4u], veil[8u * i + 5u], veil[8u * i + 6u]));
    if vinst_raw >= 0 && (inst < 0 || (vt < t && max(tint.x, max(tint.y, tint.z)) < VEIL_KEY_TINT)) {
      t = vt;
      inst = vinst_raw & ~VEIL_FLAGS;
    }
  }
  if inst < 0 {
    t = 1e30;
  }
  return vec2u(bitcast<u32>(t), bitcast<u32>(inst));
}

// Lightweight 2-word fast hit read for moving TAA (avoids inlining gbuf+veil fallback).
fn hit_fast(p: vec2i) -> vec2u {
  let b = disp.sum_at + 2u * clamped(p);
  let key = image_buf[b + 1u];
  return vec2u(image_buf[b], select(key, (key & 65535u) - 1u, (disp.flags & FLAG_PACKED_HITS) != 0u));
}

// Fast-path source hit metadata (reads the 2-word fast table directly when FLAG_FAST_META is set).
fn hit_at(p: vec2i) -> vec2u {
  if (disp.flags & FLAG_FAST_META) != 0u {
    return hit_fast(p);
  }
  return hit_of(p);
}

fn is_selected(inst: i32) -> bool {
  if (disp.flags & FLAG_HAS_SEL) == 0u || inst < 0 {
    return false;
  }
  let word = u32(inst) >> 5u;
  return word < arrayLength(&selected_bits) && (selected_bits[word] & (1u << (u32(inst) & 31u))) != 0u;
}

fn selected_at(p: vec2i) -> bool {
  if (disp.flags & FLAG_HAS_SEL) == 0u {
    return false;
  }
  let i = clamped(p);
  let flags = gbuf[8u * i + 6u];
  if (flags & UNFINISHED) != 0u {
    return false;
  }
  if is_selected(bitcast<i32>(gbuf[8u * i + 4u])) {
    return true;
  }
  if (flags & 1u) != 0u {
    let inst = bitcast<i32>(veil[8u * i + 7u]);
    return inst >= 0 && is_selected(inst & ~VEIL_FLAGS);
  }
  return false;
}

// The outline is two display pixels wide even when navigation lowers the render
// resolution. Use the same pixel centres and jitter as the image and picking.
fn selection_sample(p: vec2f, ratio: vec2f, dx: i32, dy: i32) -> vec2i {
  return vec2i(floor(p + vec2f(vec2i(dx, dy)) * ratio + 0.5));
}

fn apply_selection(color: vec3f, nearest_src: vec2i, p: vec2f, ratio: vec2f) -> vec3f {
  if (disp.flags & FLAG_HAS_SEL) == 0u {
    return color;
  }
  let c_idx = clamped(nearest_src);
  if (gbuf[8u * c_idx + 6u] & UNFINISHED) != 0u {
    return color;
  }
  let is_1d = disp.src_size.x <= 1u || disp.src_size.y <= 1u;
  // At 1:1, centre the moving outline on the display pixel between the
  // jittered rays. The nearest ray still picks the part.
  let native_taa = (disp.flags & FLAG_TAA) != 0u && all(disp.src_size == disp.dst_size) && !is_1d;
  let offset = select(vec2f(0.0), p - vec2f(nearest_src), native_taa);
  let sx = vec2i(select(-1, 1, offset.x > 0.0), 0);
  let sy = vec2i(0, select(-1, 1, offset.y > 0.0));
  let inside = selected_at(nearest_src);
  if inside {
    if is_1d {
      return mix(color, vec3f(0.18, 0.56, 0.96), 0.48);
    }
    if !native_taa || (selected_at(nearest_src + sx) && selected_at(nearest_src + sy) && selected_at(nearest_src + sx + sy)) {
      return color;
    }
  }
  // Probe every other display pixel before gathering the full mask.
  var near_sel = is_1d || inside;
  for (var y = -2; y <= 2 && !near_sel; y += 2) {
    for (var x = -2; x <= 2; x += 2) {
      if (x != 0 || y != 0) && selected_at(selection_sample(p, ratio, x, y)) {
        near_sel = true;
        break;
      }
    }
  }
  if !near_sel {
    return color;
  }
  var srow: array<u32, 7>;
  var frow: array<u32, 7>;
  for (var ry = 0; ry < 7; ry++) {
    var sb = 0u;
    var fb = 0u;
    for (var rx = 0; rx < 7; rx++) {
      let q = selection_sample(p, ratio, rx - 3, ry - 3);
      if (gbuf[8u * clamped(q) + 6u] & UNFINISHED) == 0u {
        fb |= 1u << u32(rx);
        if selected_at(q) {
          sb |= 1u << u32(rx);
        }
      }
    }
    srow[ry] = sb;
    frow[ry] = fb;
  }
  var sel_w = 0.0;
  var tot_w = 0.0;
  for (var dy = -2; dy <= 2; dy++) {
    let r = dy + 3;
    let sr = srow[r];
    let fr = frow[r];
    let su = srow[r - 1];
    let sd = srow[r + 1];
    for (var dx = -2; dx <= 2; dx++) {
      let b = u32(dx + 3);
      if ((fr >> b) & 1u) == 0u {
        continue;
      }
      let d = vec2f(f32(dx), f32(dy)) - offset;
      let w = exp(-0.42 * dot(d, d));
      tot_w += w;
      if ((sr >> b) & 1u) != 0u {
        let solid = is_1d
          || ((((sr >> (b - 1u)) | (sr >> (b + 1u))) & 1u) != 0u
          && (((su >> b) | (sd >> b)) & 1u) != 0u);
        if solid {
          sel_w += w;
        }
      }
    }
  }
  let g = select(0.0, sel_w / tot_w, tot_w > 1e-5);
  var out = color;
  if g > 0.02 {
    let lum = dot(color, vec3f(0.2126, 0.7152, 0.0722));
    let accent = mix(vec3f(0.26, 0.64, 1.0), vec3f(0.08, 0.44, 0.92), smoothstep(0.22, 0.68, lum));
    let core = smoothstep(0.06, 0.22, g);
    let casing = smoothstep(0.02, 0.08, g) * (1.0 - core) * 0.72;
    if casing > 1e-4 {
      let rim = select(vec3f(0.96, 0.98, 1.0), vec3f(0.04, 0.06, 0.10), lum > 0.38);
      out = mix(out, rim, casing);
    }
    if core > 1e-4 {
      out = mix(out, accent, core * 0.96);
    }
  }
  // Paint only the fraction outside the selection. The four bracketing
  // rays are already in the mask, centred at column and row 3.
  if !native_taa { return out; }
  let x = u32(3 + sx.x);
  let y = 3 + sy.y;
  // An unfinished neighbour says nothing about the boundary. Keep it on
  // the centre ray's side so a missing sample cannot paint a blue speck.
  let row0 = srow[3] | select(0u, ~frow[3], inside);
  let row1 = srow[y] | select(0u, ~frow[y], inside);
  let a = mix(f32((row0 >> 3u) & 1u), f32((row0 >> x) & 1u), abs(offset.x));
  let b = mix(f32((row1 >> 3u) & 1u), f32((row1 >> x) & 1u), abs(offset.x));
  return mix(out, color, mix(a, b, abs(offset.y)));
}

fn rgb_to_ycocg(c: vec3f) -> vec3f {
  let co = c.r - c.b;
  let t = c.b + co * 0.5;
  let cg = c.g - t;
  let y = t + cg * 0.5;
  return vec3f(y, co, cg);
}

fn ycocg_to_rgb(ycc: vec3f) -> vec3f {
  let t = ycc.x - ycc.z * 0.5;
  let g = ycc.z + t;
  let b = t - ycc.y * 0.5;
  let r = b + ycc.y;
  return vec3f(r, g, b);
}

// Ray-to-AABB clip from `center` towards `dst`, preserving chroma on metallic highlights.
fn clip_aabb(aabb_min: vec3f, aabb_max: vec3f, center: vec3f, dst: vec3f) -> vec3f {
  let d = dst - center;
  let eps = vec3f(1e-6);
  let t_lo = (aabb_min - center) / select(d, eps, abs(d) < eps);
  let t_hi = (aabb_max - center) / select(d, eps, abs(d) < eps);
  let t_exit = max(t_lo, t_hi);
  var t = 1.0;
  if abs(d.x) >= 1e-6 { t = min(t, t_exit.x); }
  if abs(d.y) >= 1e-6 { t = min(t, t_exit.y); }
  if abs(d.z) >= 1e-6 { t = min(t, t_exit.z); }
  return center + d * clamp(t, 0.0, 1.0);
}

fn pixel_ray(id: vec2u) -> vec3f {
  let ndc_x = (2.0 * (f32(id.x) + 0.5) / f32(disp.dst_size.x) - 1.0) * disp.curr_r.w;
  let ndc_y = (1.0 - 2.0 * (f32(id.y) + 0.5) / f32(disp.dst_size.y)) * disp.curr_u.w;
  return normalize(disp.curr_f.xyz + disp.curr_r.xyz * ndc_x + disp.curr_u.xyz * ndc_y);
}

fn floor_hit_t(d: vec3f) -> f32 {
  if (disp.flags & FLAG_HAS_FLOOR) != 0u && d.z < -1e-4 {
    let ft = (disp.curr_f.w - disp.prev_f.w) / d.z;
    if ft > 0.0 && ft < 1e7 {
      return ft;
    }
  }
  return 1e30;
}

// Two of this frame's surfaces (`surface_at`) the same: one instance, at about one depth.
fn same_surface(a: vec2u, b: vec2u) -> bool {
  let ia = bitcast<i32>(a.y);
  if ia != bitcast<i32>(b.y) {
    return false;
  }
  if ia < 0 && ia != INST_FLOOR {
    return true;
  }
  let ta = bitcast<f32>(a.x);
  let tb = bitcast<f32>(b.x);
  return abs(ta - tb) <= max(0.05 * max(ta, tb), disp.eye_delta.w * 250.0);
}

// This frame's surface at source pixel `p` (depth, instance), using precomputed floor distance `ft`.
fn surface_at_ft(p: vec2i, ft: f32) -> vec2u {
  let h = select(hit_of(p), hit_fast(p), (disp.flags & FLAG_FAST_META) != 0u);
  if bitcast<i32>(h.y) < 0 && ft < 1e29 {
    return vec2u(bitcast<u32>(ft), bitcast<u32>(INST_FLOOR));
  }
  return h;
}

// Moving-path surface test using the 2-word fast table directly (zero gbuf/veil register bloat).
fn same_fast_surface(p: vec2i, ft: f32, ref_surf: vec2u) -> bool {
  let h = hit_fast(p);
  let s = select(h, vec2u(bitcast<u32>(ft), bitcast<u32>(INST_FLOOR)), bitcast<i32>(h.y) < 0 && ft < 1e29);
  return same_surface(s, ref_surf);
}

// This frame's colour of surface `near` over the 2x2 source footprint round a display pixel:
// its taps' bilinear weights `w`, over the taps that show `near` alone, so a silhouette just
// revealed (no history) is as sharp as the source draws it, never bled with what is behind.
fn edge_aware(i0: vec2i, w: vec4f, c00: vec3f, c10: vec3f, c01: vec3f, c11: vec3f, near: vec2u, ft: f32, nearest: vec3f) -> vec3f {
  let hi = vec2i(disp.src_size) - vec2i(1);
  var sum = vec3f(0.0);
  var ws = 0.0;
  if w.x > 0.0 && same_surface(surface_at_ft(clamp(i0, vec2i(0), hi), ft), near) {
    sum += c00 * w.x;
    ws += w.x;
  }
  if w.y > 0.0 && same_surface(surface_at_ft(clamp(i0 + vec2i(1, 0), vec2i(0), hi), ft), near) {
    sum += c10 * w.y;
    ws += w.y;
  }
  if w.z > 0.0 && same_surface(surface_at_ft(clamp(i0 + vec2i(0, 1), vec2i(0), hi), ft), near) {
    sum += c01 * w.z;
    ws += w.z;
  }
  if w.w > 0.0 && same_surface(surface_at_ft(clamp(i0 + vec2i(1, 1), vec2i(0), hi), ft), near) {
    sum += c11 * w.w;
    ws += w.w;
  }
  return select(nearest, sum / max(ws, 1e-6), ws > 1e-6);
}

// A surface (depth, instance) as the history keeps it, in one word: the depth's top 16 bits
// (bfloat16: its whole range, within 0.8%, well inside the 5% a match allows) and the
// instance's 16 (mod 65533; 0xfffe the floor, 0xffff nothing).
const META_FLOOR: u32 = 0xfffeu;
const META_NONE: u32 = 0xffffu;
fn pack_meta(surf: vec2u) -> u32 {
  let inst = bitcast<i32>(surf.y);
  let inst_u = select(select(META_NONE, META_FLOOR, inst == INST_FLOOR), u32(inst) % 65533u, inst >= 0);
  return (surf.x & 0xffff0000u) | inst_u;
}
fn unpack_meta(packed: u32) -> vec2u {
  let lo = packed & 0xffffu;
  let inst = select(i32(lo), select(-1, INST_FLOOR, lo == META_FLOOR), lo >= META_FLOOR);
  return vec2u(packed & 0xffff0000u, bitcast<u32>(inst));
}
fn load_meta(p: vec2i) -> vec2u {
  return unpack_meta(textureLoad(prev_meta, p, 0).x);
}
fn store_meta(p: vec2u, surf: vec2u) {
  textureStore(curr_meta, vec2i(p), vec4u(pack_meta(surf), 0u, 0u, 0u));
}

fn meta_matches(pt: f32, pinst: i32, reproj_inst: i32, expected_t: f32, depth_tol: f32) -> bool {
  if reproj_inst >= 0 {
    // (The history keeps an instance mod 65533: `pack_meta`.)
    return pinst == i32(u32(reproj_inst) % 65533u) && abs(pt - expected_t) <= depth_tol;
  }
  if reproj_inst == INST_FLOOR {
    return pinst == INST_FLOOR && abs(pt - expected_t) <= 0.1 * expected_t;
  }
  return pinst < 0 && pinst != INST_FLOOR;
}

// The history keeps each pixel's colour and, in `.a`, how many samples it holds (of MAX_ACCUM):
// a resting picture's, all of them. While the camera is still, jittered rays landing inside the
// display pixel accumulate unconditionally (converging to multi-sample AA without silhouette
// shimmer); while moving, history weight is capped so speculars and shadows stay responsive.
const MAX_ACCUM: f32 = 24.0;
// A moving history's weight is capped by how far the picture moved under the pixel: fast
// (>= 4.5 display px a frame) it tracks; slow (<= 0.75) it holds still, a thin edge the most.
const MAX_HIST_W_FAST: f32 = 4.2;
const MAX_HIST_W_SLOW: f32 = 8.0;
const MAX_HIST_W_SLOW_EDGE: f32 = 10.0;
// At 1:1 every pixel has a ray of its own. A longer history smears fine
// detail across a turn. Keep some extra history when moving slowly for shadows.
const MAX_HIST_W_NATIVE: f32 = 2.0;
// How many standard deviations of the source's neighbourhood a moving history may stray from
// its mean (variance clipping, Salvi 2016), beyond the 2x2 footprint's own extremes.
const CLIP_GAMMA: f32 = 1.25;
// At a silhouette, the same of the taps showing the history's own surface alone, a little
// wider (one tap has no spread of its own: at least `EDGE_SIGMA_FLOOR`).
const EDGE_CLIP_GAMMA: f32 = 1.55;
const EDGE_SIGMA_FLOOR: vec3f = vec3f(0.015, 0.008, 0.008);

// This frame's surface at source pixel `p` (depth, instance), the floor's under the display
// pixel's ray `d` where no solid shows.
fn surface_at(p: vec2i, d: vec3f) -> vec2u {
  let h = hit_at(p);
  if bitcast<i32>(h.y) < 0 {
    let ft = floor_hit_t(d);
    if ft < 1e29 {
      return vec2u(bitcast<u32>(ft), bitcast<u32>(INST_FLOOR));
    }
  }
  return h;
}

// Where the history saw surface `surf` along the display pixel's ray `d`: its place in the
// history (`uv`), the 2x2 texels round it (`p0`, `pf`), and which of them are this surface's
// (`ok`, bit k: texel (k & 1, k >> 1); 0: none, or out of the history).
struct Reproj {
  uv: vec2f,
  p0: vec2i,
  pf: vec2f,
  ok: u32,
}

fn reproject(d: vec3f, surf: vec2u) -> Reproj {
  var r = Reproj(vec2f(0.0), vec2i(0), vec2f(0.0), 0u);
  let t = bitcast<f32>(surf.x);
  let inst = bitcast<i32>(surf.y);
  var p_prev = select(d, disp.eye_delta.xyz + d * t, t < 1e29);
  var rigid = true;
  if (disp.flags & FLAG_RIGID_MOTION) != 0u && inst >= 0 {
    // Parts moved since the history: carry the point back by its own instance's motion.
    let at = 3u * u32(inst);
    rigid = at + 2u < arrayLength(&motion);
    if rigid {
      let m0 = motion[at];
      let m1 = motion[at + 1u];
      let m2 = motion[at + 2u];
      let p = d * t;
      rigid = abs(m0.w) <= 1e30;
      p_prev = vec3f(dot(m0.xyz, p) + m0.w, dot(m1.xyz, p) + m1.w, dot(m2.xyz, p) + m2.w);
    }
  }
  let pz = select(-1.0, dot(p_prev, disp.prev_f.xyz), rigid);
  if pz <= 1e-4 {
    return r;
  }
  let prev_ndc = vec2f(dot(p_prev, disp.prev_r.xyz) / (pz * disp.prev_r.w), dot(p_prev, disp.prev_u.xyz) / (pz * disp.prev_u.w));
  r.uv = vec2f(prev_ndc.x * 0.5 + 0.5, 0.5 - prev_ndc.y * 0.5);
  if !(all(r.uv > vec2f(0.0)) && all(r.uv < vec2f(1.0))) {
    return r;
  }
  // Strict instance + depth validation over the 2x2 bilinear history footprint.
  let expected_t = select(1e30, length(p_prev), t < 1e29);
  let depth_tol = max(0.05 * expected_t, disp.eye_delta.w * 250.0);
  let ppx = r.uv * vec2f(disp.dst_size) - 0.5;
  r.p0 = vec2i(floor(ppx));
  r.pf = clamp(ppx - vec2f(r.p0), vec2f(0.0), vec2f(1.0));
  let dst_max = vec2i(i32(disp.hist_w) - 1, i32(disp.hist_h) - 1);
  for (var k = 0u; k < 4u; k++) {
    let pq = clamp(r.p0 + vec2i(i32(k & 1u), i32(k >> 1u)), vec2i(0), dst_max);
    let pm = load_meta(pq);
    if meta_matches(bitcast<f32>(pm.x), bitcast<i32>(pm.y), inst, expected_t, depth_tol) {
      r.ok |= 1u << k;
    }
  }
  return r;
}

// The history at texel position `p` (in texels of the active region), filtered.
fn hist_at(p: vec2f, inv: vec2f) -> vec4f {
  return textureSampleLevel(prev_hist, hist_samp, p * inv, 0.0);
}

// What the history holds of the surface `r` found, colour and weight (`.a`), or `.a` < 0: none.
// (`is_sky`: the backdrop, a smooth gradient, its footprint's bilinear blend in one fetch.)
fn history_of(r: Reproj, is_sky: bool) -> vec4f {
  let dst_max = vec2i(i32(disp.hist_w) - 1, i32(disp.hist_h) - 1);
  if is_sky && r.ok == 15u && all(r.p0 >= vec2i(0)) && all(r.p0 + vec2i(1) <= dst_max) {
    return textureSampleLevel(prev_hist, hist_samp, r.uv * disp.jitter_uv.zw, 0.0);
  }
  if r.ok == 15u && all(r.p0 >= vec2i(1)) && all(r.p0 + vec2i(2) <= dst_max) {
    // Inside a surface, away from the history's edge: Catmull-Rom in five bilinear taps
    // (Jimenez 2016), so a history resampled every frame of an orbit is not blurred again
    // each time. The cubic overshoots: the result is held to its own five taps' extremes (the
    // outer taps' weights are negative, so it never leans toward what lies past a silhouette).
    let inv = 1.0 / vec2f(textureDimensions(prev_hist));
    let f = r.pf;
    let f2 = f * f;
    let f3 = f2 * f;
    let w0 = -0.5 * f3 + f2 - 0.5 * f;
    let w1 = 1.5 * f3 - 2.5 * f2 + 1.0;
    let w2 = -1.5 * f3 + 2.0 * f2 + 0.5 * f;
    let w3 = 0.5 * f3 - 0.5 * f2;
    let w12 = w1 + w2;
    let c = vec2f(r.p0) + 0.5;
    let t12 = c + w2 / w12;
    let t0 = c - 1.0;
    let t3 = c + 2.0;
    let ta = hist_at(vec2f(t12.x, t0.y), inv);
    let tb = hist_at(vec2f(t0.x, t12.y), inv);
    let tm = hist_at(t12, inv);
    let te = hist_at(vec2f(t3.x, t12.y), inv);
    let tg = hist_at(vec2f(t12.x, t3.y), inv);
    let wsum = w12.x * w0.y + w0.x * w12.y + w12.x * w12.y + w3.x * w12.y + w12.x * w3.y;
    let cr = (ta * (w12.x * w0.y) + tb * (w0.x * w12.y) + tm * (w12.x * w12.y) + te * (w3.x * w12.y) + tg * (w12.x * w3.y)) / max(wsum, 1e-6);
    return clamp(cr, min(min(ta, tb), min(tm, min(te, tg))), max(max(ta, tb), max(tm, max(te, tg))));
  }
  // A silhouette, or the history's edge: the texels of this surface alone, weighted as a
  // bilinear tap would.
  var sum = vec4f(0.0);
  var w_sum = 0.0;
  for (var k = 0u; k < 4u; k++) {
    if (r.ok & (1u << k)) != 0u {
      let pq = clamp(r.p0 + vec2i(i32(k & 1u), i32(k >> 1u)), vec2i(0), dst_max);
      let w = select(1.0 - r.pf.x, r.pf.x, (k & 1u) != 0u) * select(1.0 - r.pf.y, r.pf.y, k >= 2u);
      sum += textureLoad(prev_hist, pq, 0) * w;
      w_sum += w;
    }
  }
  if w_sum <= 1e-4 {
    return vec4f(-1.0);
  }
  return sum / w_sum;
}

@compute @workgroup_size(8, 8)
fn composite(@builtin(global_invocation_id) id: vec3u) {
  if id.x >= disp.dst_size.x || id.y >= disp.dst_size.y {
    return;
  }
  if (disp.flags & FLAG_TILE_WRITE) != 0u {
    let src_p = vec2i(id.xy) + vec2i(i32(disp.pad1 & 0xffffu), i32(disp.pad1 >> 16u));
    let dst_p = vec2i(id.xy) + vec2i(i32(disp.pad0 & 0xffffu), i32(disp.pad0 >> 16u));
    let s = sample_img_valid(src_p);
    let c = select(stand_in(src_p), s.rgb, s.a > 0.0);
    textureStore(out_tex, dst_p, vec4f(apply_selection(c, src_p, vec2f(src_p), vec2f(1.0)), 1.0));
    return;
  }
  let ratio = vec2f(disp.src_size) / vec2f(disp.dst_size);
  let p_center = (vec2f(id.xy) + 0.5) * ratio;
  let p_unjit = p_center - 0.5 - disp.jitter_uv.xy;
  // Match floor(x + 0.5) tie-breaking with JS Math.round() and f >= 0.5 so color, metadata,
  // and pick() always agree on exact midpoints.
  let nearest_src = clamp(vec2i(floor(p_unjit + 0.5)), vec2i(0), vec2i(disp.src_size) - vec2i(1));

  // Fast selection-only re-composite from the latest resolved history without altering history.
  if (disp.flags & FLAG_REDISPLAY) != 0u {
    let base = textureLoad(prev_hist, vec2i(id.xy), 0).rgb;
    textureStore(out_tex, vec2i(id.xy), vec4f(apply_selection(base, nearest_src, p_unjit, ratio), 1.0));
    return;
  }

  // Non-TAA path (full-res rest samples or initial fallback): exact pass-through + seed history.
  if (disp.flags & FLAG_TAA) == 0u {
    let p = p_center - 0.5;
    let i0 = vec2i(floor(p));
    let f = p - floor(p);
    let s00 = sample_img_valid(i0);
    var c = s00.rgb;
    var valid = s00.a > 0.0;
    if any(f != vec2f(0.0)) {
      let s10 = sample_img_valid(i0 + vec2i(1, 0));
      let s01 = sample_img_valid(i0 + vec2i(0, 1));
      let s11 = sample_img_valid(i0 + vec2i(1, 1));
      let w00 = (1.0 - f.x) * (1.0 - f.y) * s00.a;
      let w10 = f.x * (1.0 - f.y) * s10.a;
      let w01 = (1.0 - f.x) * f.y * s01.a;
      let w11 = f.x * f.y * s11.a;
      let ws = w00 + w10 + w01 + w11;
      if ws > 0.0 {
        c = (s00.rgb * w00 + s10.rgb * w10 + s01.rgb * w01 + s11.rgb * w11) / ws;
        valid = true;
      } else {
        valid = false;
      }
    }
    if !valid {
      if (disp.flags & FLAG_HAS_HIST) != 0u {
        c = textureLoad(prev_hist, vec2i(id.xy), 0).rgb;
      } else {
        c = stand_in(nearest_src);
      }
    }
    // (Weight 1, all of MAX_ACCUM: a resting picture is the whole of what the history holds.)
    textureStore(curr_hist, vec2i(id.xy), vec4f(c, select(1.0 / 255.0, 1.0, valid)));
    store_meta(id.xy, surface_at(nearest_src, pixel_ray(id.xy)));
    if (disp.flags & FLAG_WRITE_OUT) != 0u {
      textureStore(out_tex, vec2i(id.xy), vec4f(apply_selection(c, nearest_src, p_unjit, ratio), 1.0));
    }
    return;
  }

  // Moving Temporal Super-Resolution: read the 4 enclosing source pixels once (bilinear
  // fallback + tight 2x2 YCoCg clamp + nearest sample).
  let i0 = vec2i(floor(p_unjit));
  let f = p_unjit - vec2f(i0);
  let s00 = sample_img_valid(i0);
  let s10 = sample_img_valid(i0 + vec2i(1, 0));
  let s01 = sample_img_valid(i0 + vec2i(0, 1));
  let s11 = sample_img_valid(i0 + vec2i(1, 1));
  let any_valid = (s00.a + s10.a + s01.a + s11.a) > 0.0;
  if !any_valid {
    let fallback_hist = select(vec4f(stand_in(nearest_src), 1.0 / 255.0), textureLoad(prev_hist, vec2i(id.xy), 0), (disp.flags & FLAG_HAS_HIST) != 0u);
    let kept_w = clamp(fallback_hist.a * 0.5, 1.0 / 255.0, 1.0);
    textureStore(curr_hist, vec2i(id.xy), vec4f(fallback_hist.rgb, kept_w));
    let kept_meta = select(pack_meta(vec2u(bitcast<u32>(1e30), bitcast<u32>(-1))), textureLoad(prev_meta, vec2i(id.xy), 0).x, (disp.flags & FLAG_HAS_HIST) != 0u);
    textureStore(curr_meta, vec2i(id.xy), vec4u(kept_meta, 0u, 0u, 0u));
    if (disp.flags & FLAG_WRITE_OUT) != 0u {
      textureStore(out_tex, vec2i(id.xy), vec4f(apply_selection(fallback_hist.rgb, nearest_src, p_unjit, ratio), 1.0));
    }
    return;
  }
  let w00 = (1.0 - f.x) * (1.0 - f.y) * s00.a;
  let w10 = f.x * (1.0 - f.y) * s10.a;
  let w01 = (1.0 - f.x) * f.y * s01.a;
  let w11 = f.x * f.y * s11.a;
  let w_sum = w00 + w10 + w01 + w11;
  let fallback_rgb = (s00.rgb * s00.a + s10.rgb * s10.a + s01.rgb * s01.a + s11.rgb * s11.a) / (s00.a + s10.a + s01.a + s11.a);
  let c00 = select(fallback_rgb, s00.rgb, s00.a > 0.0);
  let c10 = select(fallback_rgb, s10.rgb, s10.a > 0.0);
  let c01 = select(fallback_rgb, s01.rgb, s01.a > 0.0);
  let c11 = select(fallback_rgb, s11.rgb, s11.a > 0.0);
  let curr_rgb = select(fallback_rgb, (s00.rgb * w00 + s10.rgb * w10 + s01.rgb * w01 + s11.rgb * w11) / max(w_sum, 1e-6), w_sum > 1e-6);
  let near_x = select(c00, c10, f.x >= 0.5);
  let near_y = select(c01, c11, f.x >= 0.5);
  let nearest_rgb = select(near_x, near_y, f.y >= 0.5);

  // (How far, in display pixels, the nearest source sample landed from this pixel's centre.)
  let off_dst = (p_unjit - vec2f(nearest_src)) / ratio;
  let off_x = abs(off_dst.x) > 0.5;
  let off_y = abs(off_dst.y) > 0.5;
  let in_pixel = !off_x && !off_y;
  let g_near = exp(-2.0 * dot(off_dst, off_dst));

  let d_cur = pixel_ray(id.xy);
  let ft_cur = floor_hit_t(d_cur);
  let near = surface_at_ft(nearest_src, ft_cur);
  let native = all(disp.src_size == disp.dst_size);
  var key = near;
  var resolved = curr_rgb;
  var out_w = select(0.25, g_near, in_pixel);
  var did_update = true;

  let cam_moved =
    dot(disp.eye_delta.xyz, disp.eye_delta.xyz) > 1e-8
    || dot(disp.curr_f.xyz, disp.prev_f.xyz) < 0.999999
    || dot(disp.curr_r.xyz, disp.prev_r.xyz) < 0.999999
    || (disp.flags & FLAG_RIGID_MOTION) != 0u;

  if (disp.flags & FLAG_HAS_HIST) != 0u {
    if !cam_moved {
      // Still camera: zero motion and zero disocclusion. Accumulate every jittered ray that
      // lands inside this display pixel directly (unclipped, no silhouette rejection) so edges
      // and thin features converge smoothly to exact multi-sample AA without shimmering.
      let hist = textureLoad(prev_hist, vec2i(id.xy), 0);
      let prev_w = hist.a * MAX_ACCUM;
      if in_pixel && prev_w < MAX_ACCUM - 0.5 {
        if prev_w < 0.5 {
          // First in-pixel ray replaces the soft off-pixel fallback cleanly with zero bilinear bias.
          resolved = nearest_rgb;
          out_w = g_near;
        } else {
          let w_s = g_near;
          resolved = mix(hist.rgb, nearest_rgb, w_s / max(prev_w + w_s, 1e-6));
          out_w = min(prev_w + w_s, MAX_ACCUM);
        }
        key = near;
      } else {
        resolved = hist.rgb;
        out_w = prev_w;
        key = load_meta(vec2i(id.xy));
        did_update = false;
      }
    } else if bitcast<i32>(near.y) == -1
      && all(max(max(c00, c10), max(c01, c11)) - min(min(c00, c10), min(c01, c11)) < vec3f(0.004)) {
      // Pure smooth backdrop away from silhouettes (all 4 taps within 1/255): bilinear curr_rgb is
      // already exact, skipping 4 prev_meta loads, prev_hist fetch, and YCoCg variance clipping.
      resolved = curr_rgb;
      out_w = MAX_HIST_W_FAST;
      key = near;
    } else {
      var surf = near;
      var matched_other = false;
      var matched_rgb = nearest_rgb;
      var g_sample = g_near;
      var r = reproject(d_cur, near);
      // When an off-pixel silhouette jitter misses history, check only neighbor taps along the
      // axis(es) where `nearest_src` actually landed outside this display pixel (never cross a
      // vertical edge in X just because Y was off-pixel, which would comb sibling rows).
      if r.ok == 0u && !in_pixel {
        var best_g = -1.0;
        for (var k = 0; k < 4; k++) {
          let tc = clamp(i0 + vec2i(k & 1, k >> 1u), vec2i(0), vec2i(disp.src_size) - vec2i(1));
          if all(tc == nearest_src) {
            continue;
          }
          if (tc.x != nearest_src.x && !off_x) || (tc.y != nearest_src.y && !off_y) {
            continue;
          }
          let tap = surface_at_ft(tc, ft_cur);
          if any(tap != near) {
            let tr = reproject(d_cur, tap);
            if tr.ok != 0u {
              let toff = (p_unjit - vec2f(tc)) / ratio;
              let tg = exp(-2.0 * dot(toff, toff));
              if tg > best_g {
                best_g = tg;
                r = tr;
                surf = tap;
                matched_other = true;
                let tx = select(c00, c10, (k & 1) != 0);
                let ty = select(c01, c11, (k & 1) != 0);
                matched_rgb = select(tx, ty, k >= 2);
                g_sample = tg;
              }
            }
          }
        }
      }
      let surf_inst = bitcast<i32>(surf.y);
      let is_sky = surf_inst < 0 && surf_inst != INST_FLOOR;
      let y00 = rgb_to_ycocg(c00);
      let y10 = rgb_to_ycocg(c10);
      let y01 = rgb_to_ycocg(c01);
      let y11 = rgb_to_ycocg(c11);
      var y_min = min(min(y00, y10), min(y01, y11));
      var y_max = max(max(y00, y10), max(y01, y11));
      let luma_span = y_max.x - y_min.x;
      // Smooth backdrop (sky, or unshadowed floor gradient away from shadow edges): 1-tap hardware
      // bilinear is exact and cuts 4K history texture traffic by 5x.
      let smooth_bg = is_sky || (surf_inst == INST_FLOOR && luma_span < 0.03);
      let hist = history_of(r, smooth_bg);
      if hist.a >= 0.0 {
        var mu = 0.25 * (y00 + y10 + y01 + y11);
        var is_edge = r.ok != 15u;
        if smooth_bg && !is_edge {
          // Smooth sky or unshadowed floor interior: keep the 2x2 footprint box directly (0 extra reads).
        } else {
          let cx = f.x >= 0.5;
          let cy = f.y >= 0.5;
          let po_x = nearest_src + vec2i(select(-1, 1, cx), 0);
          let po_y = nearest_src + vec2i(0, select(-1, 1, cy));
          let ox = rgb_to_ycocg(sample_img_fast(po_x, fallback_rgb));
          let oy = rgb_to_ycocg(sample_img_fast(po_y, fallback_rgb));
          // Check depth/instance discontinuity only on silhouettes or high-contrast pixels
          // (thin struts, gear teeth, screw holes) using fast 2-word metadata (0 gbuf/veil spill).
          if (disp.flags & FLAG_FAST_META) != 0u && (is_edge || luma_span >= 0.06) {
            let s00 = same_fast_surface(i0, ft_cur, surf);
            let s10 = same_fast_surface(i0 + vec2i(1, 0), ft_cur, surf);
            let s01 = same_fast_surface(i0 + vec2i(0, 1), ft_cur, surf);
            let s11 = same_fast_surface(i0 + vec2i(1, 1), ft_cur, surf);
            is_edge = is_edge || !(s00 && s10 && s01 && s11);
            if is_edge && !native {
              // Clipped toward the taps of the history's own surface alone, so what lies past
              // a silhouette never drags a thin feature's valid history to its own colour.
              var cnt = 0.0;
              var s1 = vec3f(0.0);
              var s2 = vec3f(0.0);
              y_min = vec3f(1e9);
              y_max = vec3f(-1e9);
              if s00 { cnt += 1.0; s1 += y00; s2 += y00 * y00; y_min = min(y_min, y00); y_max = max(y_max, y00); }
              if s10 { cnt += 1.0; s1 += y10; s2 += y10 * y10; y_min = min(y_min, y10); y_max = max(y_max, y10); }
              if s01 { cnt += 1.0; s1 += y01; s2 += y01 * y01; y_min = min(y_min, y01); y_max = max(y_max, y01); }
              if s11 { cnt += 1.0; s1 += y11; s2 += y11 * y11; y_min = min(y_min, y11); y_max = max(y_max, y11); }
              if cnt == 0.0 {
                let ym = rgb_to_ycocg(matched_rgb);
                cnt = 1.0; s1 = ym; s2 = ym * ym; y_min = ym; y_max = ym;
              }
              mu = s1 / cnt;
              let spread = EDGE_CLIP_GAMMA * max(sqrt(max(s2 / cnt - mu * mu, vec3f(0.0))), EDGE_SIGMA_FLOOR);
              y_min = min(y_min, mu - spread);
              y_max = max(y_max, mu + spread);
            }
          }
          if !is_edge {
            // Inside a surface: the 2x2 footprint's box, widened by the spread of the cross, so
            // where the picture is busy valid history is not clipped to flicker.
            let n_x = select(select(y00, y10, !cx), select(y01, y11, !cx), cy);
            let n_y = select(select(y00, y10, cx), select(y01, y11, cx), !cy);
            let yn = rgb_to_ycocg(nearest_rgb);
            let m1 = (yn + n_x + n_y + ox + oy) * 0.2;
            let m2 = (yn * yn + n_x * n_x + n_y * n_y + ox * ox + oy * oy) * 0.2;
            let sigma = sqrt(max(m2 - m1 * m1, vec3f(0.0)));
            y_min = min(y_min, m1 - CLIP_GAMMA * sigma);
            y_max = max(y_max, m1 + CLIP_GAMMA * sigma);
          }
        }
        let h_ycc = clip_aabb(y_min, y_max, mu, rgb_to_ycocg(hist.rgb));
        let h_rgb = clamp(ycocg_to_rgb(h_ycc), vec3f(0.0), vec3f(1.0));

        // On flat interiors (r.ok == 15), blend bilinear curr_rgb with sharp nearest_rgb to avoid
        // spatial phase shift on gradients; on silhouettes, use only this surface's sample color.
        let sample_rgb = select(matched_rgb, mix(curr_rgb, nearest_rgb, g_sample * 0.65), !matched_other && r.ok == 15u);
        // (How far, in display pixels, the history moved under this pixel.)
        let motion_px = length(r.uv * vec2f(disp.dst_size) - (vec2f(id.xy) + 0.5));
        let slow = 1.0 - smoothstep(0.75, 4.5, motion_px);
        let fast_limit = select(MAX_HIST_W_FAST, MAX_HIST_W_NATIVE, native);
        let slow_limit = select(select(MAX_HIST_W_SLOW, MAX_HIST_W_SLOW_EDGE, is_edge), MAX_HIST_W_FAST, native);
        let w_hist = min(hist.a * MAX_ACCUM, mix(fast_limit, slow_limit, slow));
        // Steady on flat interiors (effective alpha ~0.04..0.2 as the motion slows), the clip
        // keeping it from ghosting; gentle on off-pixel silhouette taps, so a slow orbit's
        // jitter never tugs a thin edge back and forth.
        let w_sample = select(0.35 + 0.85 * g_sample, 0.30 * g_sample, matched_other) * select(1.0, 0.65, is_edge && !in_pixel);
        resolved = mix(h_rgb, sample_rgb, w_sample / max(w_hist + w_sample, 1e-6));
        out_w = min(w_hist + w_sample, MAX_ACCUM);
        key = surf;
        // At 1:1 the four current rays bracket the display pixel. Their weights
        // estimate coverage across a silhouette. Keeping just the nearest ray's
        // surface makes the whole pixel jump sides with the subpixel jitter.
        if native && is_edge {
          resolved = curr_rgb;
          out_w = g_near;
        }
      } else if !native {
        resolved = edge_aware(i0, vec4f(w00, w10, w01, w11), c00, c10, c01, c11, near, ft_cur, nearest_rgb);
      }
    }
  } else if !native {
    resolved = edge_aware(i0, vec4f(w00, w10, w01, w11), c00, c10, c01, c11, near, ft_cur, nearest_rgb);
  }

  // (Kept in 8 bits a channel, rounded at a point of its own in each pixel and frame: a
  // triangular dither of a level, Jimenez's interleaved gradient noise twice, so a blend
  // that moves a colour by less than half a level still moves it on average. Skipped when
  // an untouched still-camera pixel is copied straight through, preventing ±1 LSB drift.)
  var kept = resolved;
  if did_update {
    let seed = vec2f(id.xy) + fract(disp.jitter_uv.xy * 7.31) * 97.0;
    let n1 = fract(52.9829189 * fract(dot(seed, vec2f(0.06711056, 0.00583715))));
    let n2 = fract(52.9829189 * fract(dot(seed + vec2f(47.0, 17.0), vec2f(0.06711056, 0.00583715))));
    kept = clamp(resolved + vec3f((n1 + n2 - 1.0) / 255.0), vec3f(0.0), vec3f(1.0));
  }
  textureStore(curr_hist, vec2i(id.xy), vec4f(kept, clamp(out_w / MAX_ACCUM, 1.0 / 255.0, 1.0)));
  store_meta(id.xy, key);
  if (disp.flags & FLAG_WRITE_OUT) != 0u {
    textureStore(out_tex, vec2i(id.xy), vec4f(apply_selection(resolved, nearest_src, p_unjit, ratio), 1.0));
  }
}
