// The plain look: every pixel coloured from what it sees alone (which
// body, how far, which way the surface faces: the lit frame's first pass,
// lit/common.wgsl `G`, drawn with every body solid). A lamp at the eye, a
// tint a body, a dark line where the surface under one pixel is not the
// surface under the next; the ghosted parts' films in front, laid over it
// (lit/sheets.wgsl, its `Veil`). No looks, no shadows, no floor: that is
// the lit picture (show.wgsl), and the key L swaps the two.

struct Cam {
  eye: vec4f,
  right: vec4f,
  up: vec4f,
  fwd: vec4f,
  scale: f32,
  aspect: f32,
  width: u32,   // of the picture in `hits`, which may be smaller than the window
  height: u32,
}
struct Hit {
  t: f32,
  nx: f32,
  ny: f32,
  nz: f32,
  inst: i32,   // -1: nothing
  look: u32,
  flags: u32,
  spare: u32,
}
@group(0) @binding(0) var<uniform> cam: Cam;
@group(0) @binding(1) var<storage, read> hits: array<Hit>;
@group(0) @binding(2) var<uniform> window: vec4f; // its width and height in pixels; z: 1 if it wants light, not colours for the eye; w: 1 if any instance is selected
// The ghosts in front of each pixel (lit/common.wgsl `Veil`): what they
// send towards the eye and how they tint what is behind. Written where a
// pixel's flags say its ray crossed them (1), not where it is unfinished (4).
struct Veil {
  glare: vec3f,
  front_t: f32,
  tint: vec3f,
  front_inst: i32, // -1: no face. Bit 30: the nearest face is unsure. Bit 29: the nearest face leaves material.
}
@group(0) @binding(3) var<storage, read> veil: array<Veil>;
@group(0) @binding(4) var<storage, read> selected: array<u32>;
const UNFINISHED: u32 = 4u; // lit/common.wgsl
const UNSURE_HIT: i32 = 1 << 30;
const VEIL_EXIT: i32 = 1 << 29;
const VEIL_FLAGS: i32 = UNSURE_HIT | VEIL_EXIT;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
  // One triangle over the whole window.
  return vec4f(f32((i << 1u) & 2u) * 2.0 - 1.0, f32(i & 2u) * 2.0 - 1.0, 0.0, 1.0);
}

fn clamped(p: vec2i) -> u32 {
  let q = clamp(p, vec2i(0), vec2i(i32(cam.width) - 1, i32(cam.height) - 1));
  return u32(q.y) * cam.width + u32(q.x);
}

fn is_selected(inst: i32) -> bool {
  if inst < 0 {
    return false;
  }
  let word = u32(inst) / 32u;
  return word < arrayLength(&selected) && (selected[word] & (1u << (u32(inst) % 32u))) != 0u;
}
fn selected_at(i: u32, h: Hit) -> bool {
  if (h.flags & UNFINISHED) != 0u {
    return false;
  }
  if is_selected(h.inst) {
    return true;
  }
  if (h.flags & 1u) != 0u {
    let inst = veil[i].front_inst;
    return inst >= 0 && is_selected(inst & ~VEIL_FLAGS);
  }
  return false;
}

// A colour a body, the same every frame: its number scrambled into a hue.
fn tint(inst: i32) -> vec3f {
  var x = u32(inst) * 747796405u + 2891336453u;
  x = ((x >> ((x >> 28u) + 4u)) ^ x) * 277803737u;
  x = (x >> 22u) ^ x;
  let hue = f32(x & 1023u) / 1024.0 * 6.2831853;
  let c = 0.5 + 0.5 * cos(vec3f(hue, hue + 2.094, hue + 4.189));
  return mix(vec3f(0.80, 0.82, 0.86), c, 0.22);
}

// How far along its ray a neighbouring pixel would hit the flat surface
// through this pixel's hit: where the depths differ from that by much, an
// edge runs between the two.
fn breaks(h: Hit, o: Hit, d: vec3f, od: vec3f) -> f32 {
  if (o.inst < 0) != (h.inst < 0) {
    return 1.0;
  }
  if h.inst < 0 {
    return 0.0;
  }
  if o.inst != h.inst {
    return 1.0;
  }
  let n = vec3f(h.nx, h.ny, h.nz);
  let facing = dot(n, od);
  let on_plane = h.t * dot(n, d) / select(facing, -0.02, abs(facing) < 0.02);
  let step = abs(o.t - on_plane);
  let crease = 1.0 - dot(n, vec3f(o.nx, o.ny, o.nz));
  // A step of over two pixels' width in depth, or a turn of over about 35 degrees.
  let px = 2.0 * cam.scale / f32(cam.height) * h.t;
  return max(f32(step > 2.0 * px) , 0.6 * smoothstep(0.1, 0.3, crease));
}

fn sel_p(p: vec2i) -> bool {
  let i = clamped(p);
  return selected_at(i, hits[i]);
}

fn ray(p: vec2f) -> vec3f {
  let x = (2.0 * p.x / f32(cam.width) - 1.0) * cam.aspect * cam.scale;
  let y = (1.0 - 2.0 * p.y / f32(cam.height)) * cam.scale;
  return normalize(cam.fwd.xyz + cam.right.xyz * x + cam.up.xyz * y);
}

@fragment
fn fs(@builtin(position) pos: vec4f) -> @location(0) vec4f {
  let uv = pos.xy / window.xy;
  let size = vec2f(f32(cam.width), f32(cam.height));
  let p = vec2i(uv * size);
  let i = clamped(p);
  let h = hits[i];
  let c = vec2f(p) + 0.5;
  let d = ray(c);
  var edge = 0.0;
  let has_selection = window.w > 0.5 && (h.flags & UNFINISHED) == 0u;
  let chosen = has_selection && selected_at(i, h);
  let offs = array<vec2i, 4>(vec2i(1, 0), vec2i(-1, 0), vec2i(0, 1), vec2i(0, -1));
  for (var k = 0; k < 4; k++) {
    let j = clamped(p + offs[k]);
    let o = hits[j];
    edge = max(edge, breaks(h, o, d, ray(c + vec2f(offs[k]))));
  }
  var col: vec3f;
  if h.inst < 0 {
    // Nothing there: a quiet backdrop, lighter towards the top.
    col = mix(vec3f(0.60, 0.63, 0.68), vec3f(0.86, 0.88, 0.91), 1.0 - uv.y);
    col = mix(col, vec3f(0.12, 0.13, 0.16), 0.75 * edge);
  } else {
    let n = vec3f(h.nx, h.ny, h.nz);
    // The lamp: at the eye, a little up and to the left, so that faces
    // turned different ways are differently bright.
    let l = normalize(-d + 0.35 * cam.up.xyz - 0.25 * cam.right.xyz);
    let lit = max(dot(n, l), 0.0);
    let shine = pow(max(dot(n, normalize(l - d)), 0.0), 48.0);
    // And a little light from above (z is up), so undersides read as under.
    let sky = 0.5 + 0.5 * n.z;
    col = tint(h.inst) * (0.14 + 0.72 * lit + 0.14 * sky) + vec3f(0.10 * shine);
    col = mix(col, col * 0.25, edge);
  }
  // Plain colours are authored with a 2.2 display gamma. The veil holds
  // light, so do the blend after decoding the colour behind it.
  var light = pow(col, vec3f(2.2));
  if (h.flags & 5u) == 1u {
    let v = veil[i];
    light = v.glare + v.tint * light;
    col = pow(light, vec3f(1.0 / 2.2));
  }
  if has_selection {
    let is_1d = cam.width <= 1u || cam.height <= 1u;
    var changed = false;
    if !chosen {
      let near_sel = is_1d
        || sel_p(p + vec2i(-2, -2)) || sel_p(p + vec2i(0, -2)) || sel_p(p + vec2i(2, -2))
        || sel_p(p + vec2i(-2, 0))  || sel_p(p + vec2i(2, 0))
        || sel_p(p + vec2i(-2, 2))  || sel_p(p + vec2i(0, 2))  || sel_p(p + vec2i(2, 2));
      if near_sel {
        var srow: array<u32, 7>;
        var frow: array<u32, 7>;
        for (var ry = 0; ry < 7; ry++) {
          var sb = 0u;
          var fb = 0u;
          for (var rx = 0; rx < 7; rx++) {
            let j = clamped(p + vec2i(rx - 3, ry - 3));
            let o = hits[j];
            if (o.flags & UNFINISHED) == 0u {
              fb |= 1u << u32(rx);
              if selected_at(j, o) {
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
          let lum = dot(col, vec3f(0.2126, 0.7152, 0.0722));
          let accent = mix(vec3f(0.26, 0.64, 1.0), vec3f(0.08, 0.44, 0.92), smoothstep(0.22, 0.68, lum));
          let core = smoothstep(0.06, 0.22, g);
          let casing = smoothstep(0.02, 0.08, g) * (1.0 - core) * 0.72;
          if casing > 1e-4 {
            let rim = select(vec3f(0.96, 0.98, 1.0), vec3f(0.04, 0.06, 0.10), lum > 0.38);
            col = mix(col, rim, casing);
            changed = true;
          }
          if core > 1e-4 {
            col = mix(col, accent, core * 0.96);
            changed = true;
          }
        }
      }
    } else if is_1d {
      col = mix(col, vec3f(0.18, 0.56, 0.96), 0.48);
      changed = true;
    }
    if changed {
      light = pow(col, vec3f(2.2));
    }
  }
  // (The colours above are as the eye reads them; most windows want light.)
  return vec4f(select(col, light, window.z > 0.5), 1.0);
}
