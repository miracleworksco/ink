// The lit picture into the window. The lit frame's last pass (the crate's
// lit/shade.wgsl) has written every pixel's colour as the screen wants it
// (a word a pixel: red, green, blue, each 0 to 255 after the tone curve).
// Where the picture has as many pixels as the window this copies them.
// Where it has fewer (the eye is moving and a whole picture would take too
// long: view.rs) the window keeps what earlier pictures showed: each
// window pixel's point is found again by the depth the picture gives it,
// looked up where the last window picture showed it, held within the
// colours the new picture has about it (so what has just come into view is
// not smeared over), and the new picture's sample nearest the pixel is
// added in by how near it is. The moving picture's rays are moved by a
// different part of a pixel each time (view.rs), so the window's pixels
// gather the detail of several coarse pictures, not the blur of one. With
// nothing to keep (the first picture from a new place), each window pixel
// is a blend of the four picture pixels around it. Where placed bodies have
// moved since the picture before (a mechanism playing), each pixel's point
// is carried back by its own body's rigid motion (shade.rs `rigid_motion`);
// a body whose shape changes with time starts afresh.

struct Cam {
  eye: vec4f,
  right: vec4f,
  up: vec4f,
  fwd: vec4f,
  scale: f32,
  aspect: f32,
  width: u32,   // of the picture, which may be smaller than the window
  height: u32,
}
// The window's camera now and at the window picture before (no part-pixel
// moves: the window's pixels), and what to do.
struct Show {
  win: vec4f,    // the window's width and height in pixels; z: 1 if it wants light, not colours for the eye; w: 0 copy or blend, 1 keep from before, 2 copy or blend and remember
  jit: vec4f,    // the picture's rays moved by (x, y) of its pixels; z: the floor's height; w: 1 if there is a floor
  eye: vec4f,
  right: vec4f,  // w: the width over the height
  up: vec4f,
  fwd: vec4f,    // w: the lens's scale
  peye: vec4f,
  pright: vec4f,
  pup: vec4f,
  pfwd: vec4f,
  hist: vec4u,   // x: which half of `kept` the window picture before is in; y: 1 if any instance is selected; z: 1 if `motion` holds how bodies moved
}
@group(0) @binding(0) var<uniform> cam: Cam;
@group(0) @binding(1) var<storage, read> image: array<u32>;
@group(0) @binding(2) var<uniform> show: Show;
// What each picture pixel sees (lit/common.wgsl `G`, 8 words): its depth
// first, the placed body fifth.
@group(0) @binding(3) var<storage, read> seen: array<u32>;
// The window pictures, two halves: the one before and this one.
// Each pixel packs half-float RGB in xy, depth t in z, and instance ID in w (still 16 B/px).
@group(0) @binding(4) var<storage, read_write> kept: array<vec4u>;
@group(0) @binding(5) var<storage, read> selected: array<u32>;
// The nearest clear or ghosted face in front of the solid hit (lit/common.wgsl).
struct Veil {
  glare: vec3f,
  front_t: f32,
  tint: vec3f,
  front_inst: i32, // -1: no face. Bit 30: the nearest face is unsure. Bit 29: the nearest face leaves material.
}
@group(0) @binding(6) var<storage, read> veil: array<Veil>;
// Per placed body, three rows `[M | t]` taking a point it shows now (from
// the eye now) to where it was (from the eye before); `|t.x| > 1e30`: it
// does not move rigidly (shade.rs `rigid_motion`). Read only where `hist.z`.
@group(0) @binding(7) var<storage, read> motion: array<vec4f>;
const UNFINISHED: u32 = 4u; // lit/common.wgsl
const UNSURE_HIT: i32 = 1 << 30;
const VEIL_EXIT: i32 = 1 << 29;
const VEIL_FLAGS: i32 = UNSURE_HIT | VEIL_EXIT;
const INST_FLOOR: i32 = -2;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
  // One triangle over the whole window.
  return vec4f(f32((i << 1u) & 2u) * 2.0 - 1.0, f32(i & 2u) * 2.0 - 1.0, 0.0, 1.0);
}

fn clamped(p: vec2i) -> u32 {
  let q = clamp(p, vec2i(0), vec2i(i32(cam.width) - 1, i32(cam.height) - 1));
  return u32(q.y) * cam.width + u32(q.x);
}
fn at(p: vec2i) -> vec3f {
  let i = clamped(p);
  if !finished(i) {
    return vec3f(0.60, 0.63, 0.68);
  }
  let c = image[i];
  return vec3f(f32(c & 255u), f32((c >> 8u) & 255u), f32((c >> 16u) & 255u)) / 255.0;
}
fn finished(i: u32) -> bool {
  return (seen[8u * i + 6u] & UNFINISHED) == 0u;
}
fn is_selected(inst: i32) -> bool {
  if inst < 0 {
    return false;
  }
  let word = u32(inst) / 32u;
  return word < arrayLength(&selected) && (selected[word] & (1u << (u32(inst) % 32u))) != 0u;
}
fn selected_at(p: vec2i) -> bool {
  let i = clamped(p);
  let flags = seen[8u * i + 6u];
  if (flags & UNFINISHED) != 0u {
    return false;
  }
  if is_selected(bitcast<i32>(seen[8u * i + 4u])) {
    return true;
  }
  if (flags & 1u) != 0u {
    let inst = veil[i].front_inst;
    return inst >= 0 && is_selected(inst & ~VEIL_FLAGS);
  }
  return false;
}
// Nearest surface hit (depth t and instance ID, or 3e38 / -1 for none).
fn hit_of(p: vec2i) -> vec2u {
  let i = clamped(p);
  if !finished(i) {
    return vec2u(bitcast<u32>(3.0e38), bitcast<u32>(-1));
  }
  var t = bitcast<f32>(seen[8u * i]);
  var inst = bitcast<i32>(seen[8u * i + 4u]);
  if (seen[8u * i + 6u] & 1u) != 0u {
    let v = veil[i];
    let vinst = v.front_inst & ~VEIL_FLAGS;
    if v.front_inst >= 0 && (inst < 0 || v.front_t < t) {
      t = v.front_t;
      inst = vinst;
    }
  }
  if inst < 0 {
    t = 3.0e38;
  }
  return vec2u(bitcast<u32>(t), bitcast<u32>(inst));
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

fn kept_raw(base: u32, n: vec2i, q: vec2i) -> vec4u {
  let c = clamp(q, vec2i(0), n - 1);
  let idx = base + u32(c.y * n.x + c.x);
  if idx < arrayLength(&kept) {
    return kept[idx];
  }
  return vec4u(0u, 0u, bitcast<u32>(3.0e38), bitcast<u32>(-1));
}

fn kept_rgb(raw: vec4u) -> vec3f {
  let rg = unpack2x16float(raw.x);
  let b0 = unpack2x16float(raw.y);
  return vec3f(rg.x, rg.y, b0.x);
}

fn meta_matches(pt: f32, pinst: i32, reproj_inst: i32, expected_t: f32, depth_tol: f32) -> bool {
  if reproj_inst >= 0 {
    return pinst == reproj_inst && abs(pt - expected_t) <= depth_tol;
  }
  if reproj_inst == INST_FLOOR {
    return pinst == INST_FLOOR && abs(pt - expected_t) <= 0.1 * expected_t;
  }
  return pinst < 0 && pinst != INST_FLOOR;
}

@fragment
fn fs(@builtin(position) pos: vec4f) -> @location(0) vec4f {
  let size = vec2f(f32(cam.width), f32(cam.height));
  let ratio = size / show.win.xy;
  // Where this window pixel's middle is among the picture's samples (each
  // at its pixel's middle moved by the jitter).
  let p = pos.xy * ratio - 0.5 - show.jit.xy;
  let i = vec2i(floor(p));
  let f = p - floor(p);
  let c00 = at(i);
  let c10 = at(i + vec2i(1, 0));
  let c01 = at(i + vec2i(0, 1));
  let c11 = at(i + vec2i(1, 1));
  var c = c00;
  if any(f != vec2f(0.0)) {
    c = mix(mix(c00, c10, f.x), mix(c01, c11, f.x), f.y);
  }
  let mode = u32(show.win.w);
  let nearest = vec2i(floor(p + 0.5));
  let x = (2.0 * pos.x / show.win.x - 1.0) * show.right.w * show.fwd.w;
  let y = (1.0 - 2.0 * pos.y / show.win.y) * show.fwd.w;
  let d = normalize(show.fwd.xyz + show.right.xyz * x + show.up.xyz * y);
  let ch = hit_of(nearest);
  var store_t = bitcast<f32>(ch.x);
  var store_inst = bitcast<i32>(ch.y);
  if store_inst < 0 && show.jit.w > 0.5 && d.z < -1e-4 {
    let ft = (show.jit.z - show.eye.z) / d.z;
    if ft > 0.0 && ft < 1e7 {
      store_t = ft;
      store_inst = INST_FLOOR;
    }
  }
  if mode == 1u && finished(clamped(nearest)) {
    var v = select(d * store_t, d * 1.0e7, store_t > 1.0e30) + show.eye.xyz - show.peye.xyz;
    var rigid = true;
    if show.hist.z != 0u && store_inst >= 0 {
      let at = 3u * u32(store_inst);
      rigid = at + 2u < arrayLength(&motion);
      if rigid {
        let m0 = motion[at];
        let m1 = motion[at + 1u];
        let m2 = motion[at + 2u];
        let p = d * store_t;
        rigid = abs(m0.w) <= 1e30;
        v = vec3f(dot(m0.xyz, p) + m0.w, dot(m1.xyz, p) + m1.w, dot(m2.xyz, p) + m2.w);
      }
    }
    let z = select(-1.0, dot(v, show.pfwd.xyz), rigid);
    let q = vec2f(
      (dot(v, show.pright.xyz) / (z * show.pright.w * show.pfwd.w) + 1.0) * 0.5 * show.win.x,
      (1.0 - dot(v, show.pup.xyz) / (z * show.pfwd.w)) * 0.5 * show.win.y);
    if z > 0.0 && all(q >= vec2f(0.0)) && all(q < show.win.xy) {
      let win_i = vec2i(i32(show.win.x), i32(show.win.y));
      let base = show.hist.x * u32(win_i.x * win_i.y);
      let qp_f = q - 0.5;
      let qp = vec2i(floor(qp_f));
      let qf = clamp(qp_f - vec2f(qp), vec2f(0.0), vec2f(1.0));
      let expected_t = select(3.0e38, length(v), store_t < 1.0e30);
      let depth_tol = max(0.05 * expected_t, 0.5);
      var edge_rgb = vec3f(0.0);
      var edge_w = 0.0;
      for (var oy = 0; oy <= 1; oy++) {
        let wy = select(1.0 - qf.y, qf.y, oy == 1);
        for (var ox = 0; ox <= 1; ox++) {
          let raw = kept_raw(base, win_i, qp + vec2i(ox, oy));
          if meta_matches(bitcast<f32>(raw.z), bitcast<i32>(raw.w), store_inst, expected_t, depth_tol) {
            let w = select(1.0 - qf.x, qf.x, ox == 1) * wy;
            edge_rgb += kept_rgb(raw) * w;
            edge_w += w;
          }
        }
      }
      if edge_w > 1e-4 {
        let y00 = rgb_to_ycocg(c00);
        let y10 = rgb_to_ycocg(c10);
        let y01 = rgb_to_ycocg(c01);
        let y11 = rgb_to_ycocg(c11);
        let ycc_min = min(min(y00, y10), min(y01, y11));
        let ycc_max = max(max(y00, y10), max(y01, y11));
        let mu = 0.25 * (y00 + y10 + y01 + y11);
        let h_ycc = clip_aabb(ycc_min, ycc_max, mu, rgb_to_ycocg(edge_rgb / edge_w));
        let h = clamp(ycocg_to_rgb(h_ycc), vec3f(0.0), vec3f(1.0));
        let off = (p - vec2f(nearest)) / ratio;
        let g = exp(-2.0 * dot(off, off));
        let sample_rgb = mix(c, at(nearest), g * 0.65);
        c = mix(h, sample_rgb, 0.16 + 0.34 * g);
      }
    }
  }
  let n = vec2u(show.win.xy);
  let px = vec2u(pos.xy);
  if mode != 0u && all(px < n) {
    let here = (1u - show.hist.x) * n.x * n.y + px.y * n.x + px.x;
    if here < arrayLength(&kept) {
      kept[here] = vec4u(pack2x16float(c.rg), pack2x16float(vec2f(c.b, 0.0)), bitcast<u32>(store_t), bitcast<u32>(store_inst));
    }
  }
  // Selection belongs to this composite alone. History keeps the unmarked colour.
  // Pure-exterior anti-aliased studio silhouette (crisp cobalt core + adaptive contrast casing)
  // via 2x2-opened 5x5 isotropic Gaussian mask. Early-exits in 1 read inside selected parts and
  // 8 even-stride probes on background (~98.5% of screen), reading each 7x7 neighbour at most once.
  if show.hist.y != 0u && finished(clamped(nearest)) {
    let is_1d = cam.width <= 1u || cam.height <= 1u;
    let chosen = selected_at(nearest);
    if !chosen {
      // Every >=2x2 selected block intersecting [-2..2]^2 must hit at least one even-coordinate probe.
      let near_sel = is_1d
        || selected_at(nearest + vec2i(-2, -2)) || selected_at(nearest + vec2i(0, -2)) || selected_at(nearest + vec2i(2, -2))
        || selected_at(nearest + vec2i(-2, 0))  || selected_at(nearest + vec2i(2, 0))
        || selected_at(nearest + vec2i(-2, 2))  || selected_at(nearest + vec2i(0, 2))  || selected_at(nearest + vec2i(2, 2));
      if near_sel {
        var srow: array<u32, 7>;
        var frow: array<u32, 7>;
        for (var ry = 0; ry < 7; ry++) {
          var sb = 0u;
          var fb = 0u;
          for (var rx = 0; rx < 7; rx++) {
            let q = nearest + vec2i(rx - 3, ry - 3);
            if finished(clamped(q)) {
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
            let w = exp(-0.42 * f32(dx * dx + dy * dy));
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
        if g > 0.02 {
          let lum = dot(c, vec3f(0.2126, 0.7152, 0.0722));
          let accent = mix(vec3f(0.26, 0.64, 1.0), vec3f(0.08, 0.44, 0.92), smoothstep(0.22, 0.68, lum));
          let core = smoothstep(0.06, 0.22, g);
          let casing = smoothstep(0.02, 0.08, g) * (1.0 - core) * 0.72;
          if casing > 1e-4 {
            let rim = select(vec3f(0.96, 0.98, 1.0), vec3f(0.04, 0.06, 0.10), lum > 0.38);
            c = mix(c, rim, casing);
          }
          if core > 1e-4 {
            c = mix(c, accent, core * 0.96);
          }
        }
      }
    } else if is_1d {
      c = mix(c, vec3f(0.18, 0.56, 0.96), 0.48);
    }
  }
  // The display's curve undone where the window's format applies it again.
  let light = select(pow((c + 0.055) / 1.055, vec3f(2.4)), c / 12.92, c <= vec3f(0.04045));
  return vec4f(select(c, light, show.win.z > 0.5), 1.0);
}
