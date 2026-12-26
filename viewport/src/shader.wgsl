// The first thing each pixel's ray hits, in single precision.
//
// Lines starting `//S:` are switched on when work is counted per pixel;
// `//E:` for the frame's own entry point; `//F:` or `//D:` for a fused or
// Dekker's product; `//H:` when geometry overflows Bank 0 (`prg`)
// into `geo_hi` (`texture_2d_array<u32>`); `//K:` and `//Q:` for boxes marched with a formula (a
// refused box: a fitted body's, or any of a part drawn from its formula;
// frame.rs `Switches`): `//K:` marches it in the walk, `//Q:` notes it for
// the formula pass (lit/formula_walk.wgsl). Without either it is passed.
// MAXSTEPS, TREE_STACK and the slices' numbers are put in front by frame.rs.

struct Cam {
  eye: vec4f,
  right: vec4f,
  up: vec4f,
  fwd: vec4f,
  scale: f32,
  aspect: f32,
  width: u32,
  height: u32,
}
struct TNode {
  lo: vec3f,
  a: u32,
  hi: vec3f,
  b: u32,
}
// (What a moving picture's walk reads of a body first, its map and box
// (`FAST_F32`), in the first 64 bytes; what it reads next before the rest.)
struct Inst {
  m0: vec4f,
  m1: vec4f,
  m2: vec4f,
  n: vec4f,
  root: u32,
  depth: u32,
  la: u32,
  body: u32,
  anchor: vec4f,
  s0: vec4f,
  s1: vec4f,
  s2: vec4f,
  lo: vec4f,     // the body's low corner, mm
  unit: vec4f,   // a grid unit, mm; w = 1 for deforming instances
}
struct Hit {
  t: f32,
  nx: f32,
  ny: f32,
  nz: f32,
  cell: i32,
  inst: i32,
}
struct Meta {
  aidx: u32,
  ops: u32,
  prg_len: u32,
  cell: f32,  // near-real's `cell`, mm
  tree: u32,
  surf: u32,
  irec: u32,
  looks: u32,
  sky: u32,
  sum_at: u32,
  spare0: u32,
  geo_split: u32,
}

@group(0) @binding(0) var<uniform> cam: Cam;
// The scene's tables in 16-byte rows (frame::Meta's `irec`, `looks`, `sky`
// are word offsets, each a multiple of 4: lit/mod.rs).
@group(0) @binding(1) var<storage, read> tables: array<vec4u>;
@group(0) @binding(2) var<storage, read> insts: array<Inst>;
@group(0) @binding(4) var<storage, read> prg: array<u32>;
//H: @group(0) @binding(5) var geo_hi: texture_2d_array<u32>;
@group(0) @binding(6) var<storage, read_write> hits: array<Hit>;
@group(0) @binding(7) var<uniform> lay: Meta;
//S: @group(0) @binding(9) var<storage, read_write> stats: array<vec4u>;

fn geo_word(idx: u32) -> u32 {
//H:   if lay.geo_split != 0u && idx >= lay.geo_split {
//H:     let hi = idx - lay.geo_split;
//H:     let texel = hi >> 2u;
//H:     let x = i32(texel & 1023u);
//H:     let y = i32((texel >> 10u) & 1023u);
//H:     let layer = i32(texel >> 20u);
//H:     let v = textureLoad(geo_hi, vec2i(x, y), layer, 0);
//H:     let lo2 = select(v.x, v.y, (hi & 1u) != 0u);
//H:     let hi2 = select(v.z, v.w, (hi & 1u) != 0u);
//H:     return select(lo2, hi2, (hi & 2u) != 0u);
//H:   }
  return prg[idx];
}

fn tlas_node(i: u32) -> TNode {
  let p = tables[2u * i];
  let q = tables[2u * i + 1u];
  return TNode(bitcast<vec3f>(p.xyz), p.w, bitcast<vec3f>(q.xyz), q.w);
}
fn tree_at(i: u32) -> u32 {
  return geo_word(lay.tree + i);
}
fn surf_u32(i: u32) -> u32 {
  return geo_word(lay.surf + i);
}
fn surf_at(i: u32) -> f32 {
  return bitcast<f32>(geo_word(lay.surf + i));
}

// A surface along the ray, s running 0 to 1 across the box, is a quadratic
// (l0 s + l1) s + l2: a plane or a quadric as it is. p + k sqrt(q)
// (scene.rs, "rule") is the plane p and the quadric Q = k^2 q - p^2 with a
// rule over their two signs; p + k |plane| ("fold") is p + k plane, p - k
// plane and the plane, again with a rule. So a surface is up to three
// quadratics ("parts"), and all the solver ever asks of one is its roots.
var<private> n_atoms: u32;
var<private> nearest: u32;   // the surface whose crossing is nearest the way in
var<private> gap: f32;
var<private> ops_at: u32;
var<private> table: u32;     // a truth table of up to 32 bits
var<private> ref0: u32;      // the box's surfaces if one or two, else
var<private> ref1: u32;      // (ref0) where their list starts
var<private> tabled: bool;
var<private> which: u32;     // the surface crossed
var<private> leaving: bool;  // crossed going out of the material
var<private> thin: f32;      // THIN as a fraction of the ray's stretch in the box
var<private> m_rp: u32;      // surfaces p + k sqrt(q) with k > 0, a bit each
var<private> m_rn: u32;      // the same with k < 0
var<private> m_f: u32;       // surfaces p + k |plane|
var<private> steps: u32;
var<private> solves: u32;
// The work a pixel's rays have done, in units (a step through a tree; a
// pass over a box's surfaces: a unit a surface, and a unit for every
// eight steps of its and/or/not tree for each of the four crossings it
// yields), and the most they may do (`budget`, set by a program that
// bounds it: the lit frame's passes, lit/common.wgsl `Round`; unbounded
// otherwise). Work is paid for before it is done: where the next piece of
// it would pass the budget, the ray stops short of it (`halt` STOPPED) and
// the walk over the bodies (lit/common.wgsl) asks for more and walks the
// body it stopped in again, or stops for good (RAN_OUT: drawn again in a
// later round, or past the ladder's top not drawn in this picture). README,
// "Bounded submissions".
var<private> spent: u32;
var<private> budget: u32 = 0xffffffffu;
var<private> halt: u32;
var<private> tier: u32;     // the step of the ladder the budget is on (lit/common.wgsl)
const STOPPED: u32 = 1u;
const RAN_OUT: u32 = 2u;
// The quick march (`//K:`, shapes.rs `Cross::Quick`) left a box to the
// proving march and nothing nearer was found: drawn again in the next
// round by the proving march (lit/common.wgsl `end_work`).
const DEFER: u32 = 4u;
fn ran_out() -> bool {
  return halt >= RAN_OUT;
}
// Pay `n` units for the work about to be done; false (and STOPPED) where
// that would pass the budget, and nothing is paid.
//K: fn changing_pay(n: u32) -> bool {
//K:   return spend(n);
//K: }
fn spend(n: u32) -> bool {
  if !BOUNDED {
    return true;
  }
  if spent + n > budget {
    halt = max(halt, STOPPED);
    return false;
  }
  spent += n;
  return true;
}
var<private> entered_insts: u32;
// Three things a program that follows other rays than the eye's sets
// (the lit frame: lamps, clear walls). Whoever does not leaves them be.
var<private> ray_from: vec3f;      // where the ray starts, from the eye, mm
var<private> seam: bool = true;    // a ray that comes into a box in material has its hit there
// The clear walls' ray (sheets.wgsl): `seam` only where the box is come into
// through its body's bounds, or the ray was out of material SEAM_NEAR
// before the way in. A box whose slot beside it is empty may have material there (the
// exporter leaves out boxes wholly in material), and the face between them is no face. (Boxes of a part drawn
// from its formula: no `seam`.)
var<private> seam_walls: bool = false;
const SEAM_NEAR: f32 = 2e-3;
// A cut of the scene (lit/common.wgsl `slice_walk`; nothing sets it but the
// lit frame's passes): the ray begins `clip_t` along (what is before it is
// cut away). `capping`: where it begins inside a body's material, that is
// its hit, on the cut, facing `cap_n`. Whether it does is the first box of
// the body the ray meets from there (`cap_pending`): fitted bodies and
// parts drawn from their formula keep boxes only about their surfaces, so
// a point deep in a solid is in no box, and its material is what the first
// box past it starts in (solve's `start_in` or the formula march's
// `cross_started_in`).
var<private> clip_t: f32 = 0.0;
var<private> capping: bool = false;
var<private> cap_n: vec3f;
var<private> cap_pending: bool = false;
var<private> start_in: bool;
// The nearest along the ray a box of a part drawn from its formula was
// left unsure (`//K:`, shapes.rs `changing_cross`): a hit no nearer than
// it, or no hit at all, is unsure (a wall may have been passed there).
var<private> unsure_from: f32 = 1e30;
// The nearest along the ray a march of a part drawn from its formula passed
// values at or above zero but within their rounding of it (shapes.rs
// `cross_band`): a graze shallower than rounding may be there, which a
// reference in double calls a wall (the heat exchanger's: 0.8 nanometres
// deep for 7 micrometres along a ray). The answer is unsure from there
// unless the ray's hit is no more than BAND_EXCUSE beyond it (a depth the
// picture is held to anyway: any wall in the band is that near), or for a
// lamp's ray, unless it is stopped (`band_unsure`).
var<private> band_from: f32 = 1e30;
const BAND_EXCUSE: f32 = 0.008;
fn band_unsure(hit: f32, lamp: bool) {
  if band_from < 1e30 && (hit >= 1e30 || (!lamp && hit - band_from > BAND_EXCUSE)) {
    unsure_from = min(unsure_from, band_from);
  }
}
// The nearest along the ray a box was left by the quick march to the
// proving one (`//K:`, shapes.rs `Cross::Quick`): a hit no nearer than it,
// or none, is not an answer; the pixel is drawn again (DEFER).
var<private> defer_from: f32 = 1e30;
// A first-hit picture's pixel whose answer is unsure: its word has this bit.
const UNSURE_HIT: u32 = 0x40000000u;
var<private> tnodes: u32;    // counted: boxes solved with 2 to 4 surfaces, and (from bit 16) more

// The box's jth surface: its kind and where its numbers are.
fn surface(j: u32) -> u32 {
  if n_atoms <= 2u {
    return select(ref1, ref0, j == 0u);
  }
  return geo_word(lay.aidx + ref0 + j);
}

fn opb(i: u32) -> u32 {
  return (geo_word(lay.ops + (i >> 2u)) >> ((i & 3u) * 8u)) & 255u;
}

// A quadric c (ten numbers at surf_at(at)) along x + D s.
fn along(at: u32, plane: bool, x: vec3f, D: vec3f) -> vec3f {
  let c0 = surf_at(at);
  let g = vec3f(surf_at(at + 1u), surf_at(at + 2u), surf_at(at + 3u));
  if plane {
    return vec3f(0.0, dot(g, D), c0 + dot(g, x));
  }
  let sq = vec3f(surf_at(at + 4u), surf_at(at + 5u), surf_at(at + 6u));
  let mx = vec3f(surf_at(at + 7u), surf_at(at + 8u), surf_at(at + 9u)); // xy, xz, yz
  let a = dot(sq, D * D) + mx.x * D.x * D.y + mx.y * D.x * D.z + mx.z * D.y * D.z;
  let b = dot(g, D) + 2.0 * dot(sq, x * D) + mx.x * (x.x * D.y + x.y * D.x) + mx.y * (x.x * D.z + x.z * D.x) + mx.z * (x.y * D.z + x.z * D.y);
  let c = c0 + dot(g, x) + dot(sq, x * x) + mx.x * x.x * x.y + mx.y * x.x * x.z + mx.z * x.y * x.z;
  return vec3f(a, b, c);
}

// Each bit in nz has one packed word. Count through this bit so even a
// missing coefficient reads inside the record (the preceding coefficient,
// or the header before the first). Neighbouring rays can then load together
// even when their surfaces store different coefficients.
fn unit_coeff(base: u32, nz: u32, um: u32, us: u32, bit: u32) -> f32 {
  let unit = select(0.0, select(1.0, -1.0, (us & bit) != 0u), (um & bit) != 0u);
//H:   // The overflow texture costs more to read than the branch saves.
//H:   if (nz & bit) == 0u { return unit; }
  let rank = countOneBits(nz & (2u * bit - 1u));
  let word = surf_u32(base - 1u + rank);
  return bitcast<f32>(select(bitcast<u32>(unit), word, (nz & bit) != 0u));
}

fn along_unit_plane(base: u32, h: u32, x: vec3f, D: vec3f) -> vec3f {
  let nz = h & 15u;
  let um = (h >> 4u) & 15u;
  let us = (h >> 8u) & 15u;
  let c0 = unit_coeff(base, nz, um, us, 1u);
  let gx = unit_coeff(base, nz, um, us, 2u);
  let gy = unit_coeff(base, nz, um, us, 4u);
  let gz = unit_coeff(base, nz, um, us, 8u);
  let g = vec3f(gx, gy, gz);
  return vec3f(0.0, dot(g, D), c0 + dot(g, x));
}

fn along_unit_quadric(base: u32, h: u32, x: vec3f, D: vec3f) -> vec3f {
  let nz = h & 1023u;
  let um = (h >> 10u) & 1023u;
  let us = (h >> 20u) & 1023u;
  let c0 = unit_coeff(base, nz, um, us, 1u);
  let gx = unit_coeff(base, nz, um, us, 2u);
  let gy = unit_coeff(base, nz, um, us, 4u);
  let gz = unit_coeff(base, nz, um, us, 8u);
  let sx = unit_coeff(base, nz, um, us, 16u);
  let sy = unit_coeff(base, nz, um, us, 32u);
  let sz = unit_coeff(base, nz, um, us, 64u);
  let g = vec3f(gx, gy, gz);
  let sq = vec3f(sx, sy, sz);
  var a = dot(sq, D * D);
  var b = dot(g, D) + 2.0 * dot(sq, x * D);
  var c = c0 + dot(g, x) + dot(sq, x * x);
  if ((nz | um) & 896u) != 0u {
    let mxy = unit_coeff(base, nz, um, us, 128u);
    let mxz = unit_coeff(base, nz, um, us, 256u);
    let myz = unit_coeff(base, nz, um, us, 512u);
    a += mxy * D.x * D.y + mxz * D.x * D.z + myz * D.y * D.z;
    b += mxy * (x.x * D.y + x.y * D.x) + mxz * (x.x * D.z + x.z * D.x) + myz * (x.y * D.z + x.z * D.y);
    c += mxy * x.x * x.y + mxz * x.x * x.z + myz * x.y * x.z;
  }
  return vec3f(a, b, c);
}

// A crossing counts from WIN before the box, so that rounding cannot drop
// one on a face from both boxes that share the face (near-real: 5e-7, in
// double).
const WIN: f32 = 1e-5;
// Material the ray is in for under THIN millimetres is not there: two
// surfaces that should coincide and miss by nanometres (the
// reference's rule and its 100 nm). Both its
// crossings are passed, in whichever boxes they fall: a box looks THIN past
// its far face for the way out, and THIN in from its near face.
const THIN: f32 = 1e-4;

// The signs of every surface's parts, a bit a surface: x, y, z the first,
// second and third part. Which surfaces are negative by their own rules:
fn negative(n: vec3u) -> u32 {
  let plain = ~(m_rp | m_rn | m_f);
  // p + k sqrt(q) < 0: p < 0 and Q < 0 (k > 0), p < 0 or Q > 0 (k < 0).
  // p + k |plane| < 0: the part for the side of the plane the point is on.
  return (n.x & plain) | (m_rp & n.x & n.y) | (m_rn & (n.x | ~n.y)) | (m_f & ((n.x & ~n.z) | (n.y & n.z)));
}
// Is a point in the material, by the box's and/or tree over those signs?
fn inside(bits: u32) -> bool {
  if tabled { // a truth table over the signs
    return ((table >> bits) & 1u) != 0u;
  }
  if opb(ops_at) == 255u {
    return ((opb(ops_at + 1u + (bits >> 3u)) >> (bits & 7u)) & 1u) != 0u;
  }
  // Shared web walks accept either representation. Specialized walks can fold the tag test.
  if OPS_REG64 || opb(ops_at) == 253u {
    // Register-allocated boolean DAG (<= 64 live bits in two u32 scalars, zero local-memory spill).
    var r0 = 0u;
    var r1 = 0u;
    let count = opb(ops_at + 1u);
    var last = 0u;
    for (var k = 0u; k < count; k++) {
      let o = ops_at + 2u + 3u * k;
      let hd = opb(o);
      let kind = hd >> 6u;
      let dst = hd & 63u;
      let a = opb(o + 1u);
      // Neighbouring rays need different operations. Read the whole step
      // together and select its result (sign, and, or, not) in registers.
      let b = opb(o + 2u);
      let va = (select(r1, r0, a < 32u) >> (a & 31u)) & 1u;
      let vb = (select(r1, r0, b < 32u) >> (b & 31u)) & 1u;
      let sign_bit = (bits >> (a & 31u)) & 1u;
      let low = select(sign_bit, va & vb, kind == 1u);
      let high = select(va | vb, va ^ 1u, kind == 3u);
      last = select(low, high, kind >= 2u);
      let mask = 1u << (dst & 31u);
      if dst < 32u {
        r0 = (r0 & ~mask) | (last << (dst & 31u));
      } else {
        r1 = (r1 & ~mask) | (last << (dst & 31u));
      }
    }
    return last != 0u;
  }
  // Steps in order, each an and/or/not of earlier steps or a surface's sign.
  var v: array<u32, 8>;
  let count = opb(ops_at + 1u);
  var last = 0u;
  for (var k = 0u; k < count; k++) {
    let o = ops_at + 2u + 3u * k;
    let kind = opb(o);
    let a = opb(o + 1u);
    let b = opb(o + 2u);
    let va = (v[a >> 5u] >> (a & 31u)) & 1u;
    let vb = (v[b >> 5u] >> (b & 31u)) & 1u;
    if kind == 2u {
      last = (bits >> a) & 1u;
    } else if kind == 3u {
      last = va & vb;
    } else if kind == 4u {
      last = va | vb;
    } else {
      last = va ^ 1u;
    }
    v[k >> 5u] = (v[k >> 5u] & ~(1u << (k & 31u))) | (last << (k & 31u));
  }
  return last != 0u;
}
// A crossing of part `code >> 5` of surface `code & 31` turns its sign.
fn turned(n: vec3u, code: u32) -> vec3u {
  let part = code >> 5u;
  let bit = 1u << (code & 31u);
  return n ^ vec3u(select(0u, bit, part == 0u), select(0u, bit, part == 1u), select(0u, bit, part == 2u));
}

// The solver keeps no list of crossings. A pixel's own list is not memory to
// a GPU: it is cleared at every call and read through a chain of selects,
// so a list with room for 32 surfaces made a box of five cost ten times a
// box of one (README, "Light frames"). Instead the surfaces are gone over
// ("a pass") and the four nearest crossings after a given one kept, in
// order; when those are used up and there are more, the surfaces are gone
// over again from the last. Most boxes are done in one pass. A crossing is
// (s, q): where it is along the stretch, and q, which says whose it is and
// puts crossings at the same s in the order they were found (surface j,
// part, root: q = j * 8 + part * 2 + root).
var<private> ngs: vec3u;     // the signs of every surface's parts, a bit a surface
// The same at s = -seam_from (`solve`'s `near`): where a ray that comes into a
// box in material was a little before it.
var<private> ngs_before: vec3u;
var<private> seam_from: f32 = 1e30;
var<private> neg_before: bool;
var<private> from_s: f32;    // crossings up to this one are done with
var<private> from_q: u32;
var<private> e_s: vec4f;     // the next crossings after it, nearest first,
var<private> e_q: vec4u;
var<private> e_n: u32;       // how many of them,
var<private> e_more: bool;   // and whether there are more behind them

// (//TEMPLATE-BEGIN and //TEMPLATE-END used to hold a solver that main.rs
// made three times over. Nothing is made from them now; they stay, empty,
// for any other text of the program that still cuts the shader at them.)
//TEMPLATE-BEGIN
//TEMPLATE-END

// A crossing found: kept if it comes after (from_s, from_q) and is among
// the four nearest such.
fn offer(s: f32, q: u32) {
  if !(s > from_s || (s == from_s && q > from_q)) {
    return;
  }
  // Each sweep offers crossings in increasing q (surface, part, root).
  // Equal distances stay in that order. Shift the slots after the first
  // strictly farther crossing, dropping the fourth when the list is full.
  let before = vec4f(s) < e_s;
  let shift = vec4<bool>(false, before.xyz);
  e_s = select(select(e_s, vec4f(s), before), e_s.xxyz, shift);
  e_q = select(select(e_q, vec4u(q), before), e_q.xxyz, shift);
  e_n++;
}

// One part, q.x s^2 + q.y s + q.z: its roots inside the window are offered
// as crossings, and its sign where the window starts is returned (true:
// negative). The sign is never asked of the numbers again: far before the
// box it is the leading term's, and every root passed since turns it. So
// what the solver believes about a sign and where it believes the sign
// changes cannot disagree, whatever the rounding. `loud` parts are real
// surfaces (the nearest crossing to the way in is the wall when the ray
// comes in already in material).
fn roots(q: vec3f, code: u32, loud: bool) -> bool {
  let A = q.x;
  let B = q.y;
  let C = q.z;
  var neg = select(select((C < 0.0), (B > 0.0), (B != 0.0)), (A < 0.0), (A != 0.0));
  if SEAM_WALLS {
    neg_before = neg;
  }
  var r0 = 1e30;
  var r1 = 1e30;
  if A == 0.0 {
    if B != 0.0 {
      r0 = -C / B;
    }
  } else {
    let disc = B * B - 4.0 * A * C;
    if disc > 0.0 { // (touching zero without crossing it turns nothing)
      let sq = sqrt(disc);
      let v = -0.5 * (B + select(sq, -sq, B < 0.0));
      r0 = v / A;
      r1 = C / v;
    }
  }
  for (var i = 0u; i < 2u; i++) {
    let rr = select(r1, r0, i == 0u);
    if rr >= 1e30 {
      continue;
    }
    if NEED_NORMAL && loud && abs(rr) < gap {
      gap = abs(rr);
      nearest = code & 31u;
    }
    if SEAM_WALLS && rr <= -seam_from {
      neg_before = !neg_before;
    }
    if rr > -WIN {
      if rr < 1.0 + WIN + thin {
        offer(rr, ((code & 31u) << 3u) | ((code >> 5u) << 1u) | i);
      }
    } else {
      neg = !neg;
    }
  }
  return neg;
}

fn roots_plane(B: f32, C: f32, j: u32) -> bool {
  var neg = select((C < 0.0), (B > 0.0), (B != 0.0));
  if SEAM_WALLS {
    neg_before = neg;
  }
  if B != 0.0 {
    let rr = -C / B;
    if rr < 1e30 {
      if NEED_NORMAL && abs(rr) < gap {
        gap = abs(rr);
        nearest = j;
      }
      if SEAM_WALLS && rr <= -seam_from {
        neg_before = !neg_before;
      }
      if rr > -WIN {
        if rr < 1.0 + WIN + thin {
          offer(rr, j << 3u);
        }
      } else {
        neg = !neg;
      }
    }
  }
  return neg;
}

// A pass over the box's surfaces: the next crossings after (from_s,
// from_q), and every part's sign where the window starts. Paid for first:
// a unit a surface, and for each of the (at most four) crossings it yields
// the steps of the and/or/not tree `inside` goes through, a unit for eight
// (none for a box whose tree is a table). False, and nothing done, where
// that would pass the budget.
fn sweep(x: vec3f, D: vec3f) -> bool {
  var units = max(n_atoms, 1u);
  if !tabled && opb(ops_at) != 255u {
    units += 4u * ((opb(ops_at + 1u) + 7u) >> 3u);
  }
  if !spend(units) {
    return false;
  }
  e_n = 0u;
  e_s = vec4f(1e30);
  e_q = vec4u(0xffffffffu);
  nearest = 0u;
  gap = 1e30;
  m_rp = 0u;
  m_rn = 0u;
  m_f = 0u;
  var ng = vec3u(0u);
  var ngb = vec3u(0u);
  for (var j = 0u; j < n_atoms; j++) {
    let r = surface(j);
    let kind = r >> 30u;
    let at = r & 0x3fffffffu;
    let bit = 1u << j;
    // Every lane needs the first word (masks or the fold's k). Fetch
    // it together before the lanes split by surface kind.
    let hdr = surf_u32(at);
    if kind == 0u {
      let q = along_unit_plane(at + 1u, hdr, x, D);
      ng.x |= select(0u, bit, roots_plane(q.y, q.z, j));
      if SEAM_WALLS { ngb.x |= select(0u, bit, neg_before); }
    } else if kind == 1u {
      ng.x |= select(0u, bit, roots(along_unit_quadric(at + 1u, hdr, x, D), j, true));
      if SEAM_WALLS { ngb.x |= select(0u, bit, neg_before); }
    } else if kind == 2u {
      // p + k sqrt(q): sparse plane p and sparse quadric Q; bit 14 of mask is k < 0.
      // With only the low mask bits set, there are no implicit units.
      let pm = hdr & 15u;
      let qm = (hdr >> 4u) & 1023u;
      ng.x |= select(0u, bit, roots(along_unit_plane(at + 1u, pm, x, D), j, false));
      if SEAM_WALLS { ngb.x |= select(0u, bit, neg_before); }
      ng.y |= select(0u, bit, roots(along_unit_quadric(at + 1u + countOneBits(pm), qm, x, D), j | 32u, true));
      if SEAM_WALLS { ngb.y |= select(0u, bit, neg_before); }
      if (hdr & 16384u) == 0u {
        m_rp |= bit;
      } else {
        m_rn |= bit;
      }
    } else {
      // p + k |plane|: each side of the plane on its own, nothing squared.
      let k = bitcast<f32>(hdr);
      let p = along(at + 1u, false, x, D);
      let l = along(at + 11u, true, x, D);
      ng.x |= select(0u, bit, roots(p + k * l, j, true));
      if SEAM_WALLS { ngb.x |= select(0u, bit, neg_before); }
      ng.y |= select(0u, bit, roots(p - k * l, j | 32u, true));
      if SEAM_WALLS { ngb.y |= select(0u, bit, neg_before); }
      ng.z |= select(0u, bit, roots(l, j | 64u, false));
      if SEAM_WALLS { ngb.z |= select(0u, bit, neg_before); }
      m_f |= bit;
    }
  }
  // Count every crossing past the resume key, even one beyond the
  // nearest four. Only the finished sweep needs the list size and overflow.
  e_more = e_n > 4u;
  e_n = min(e_n, 4u);
  ngs = ng;
  if SEAM_WALLS { ngs_before = ngb; }
  return true;
}

// near-real's `tree` (common.h) as a sweep. The ray inside the box is
// x + D s, s from 0 to 1. Returns s of the first crossing into material
// that is not a sheet (or out of it, for a ray that starts inside the box in
// material), or 9 for none.
fn solve(prog: u32, x: vec3f, D: vec3f, entered: bool, near: f32) -> f32 {
  return solve_w0(prog, geo_word(prog), x, D, entered, near);
}

fn solve_w0(prog: u32, w0: u32, x: vec3f, D: vec3f, entered: bool, near: f32) -> f32 {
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
//S:   tnodes += select(select(1u << 16u, 1u, n_atoms <= 4u), 0u, n_atoms <= 1u);
  from_s = -1e30;
  from_q = 0u;
  seam_from = near;
  start_in = false;
  var state = false;
  var phase = 1u;
  var bits = 0u;
  var ng = vec3u(0u);
  var c = 0.0;
  var first = 0u;
  // Up to 32 surfaces of three parts of two roots, four crossings
  // per sweep. Only the first sweep establishes the material at entry.
  for (var batch = 0u; batch < 32u * 3u * 2u / 4u; batch++) {
    if !sweep(x, D) {
      return 9.0; // out of work: the walk retries this box with more
    }
    if batch == 0u {
      ng = ngs;
      bits = negative(ng);
      state = inside(bits);
      var wall = entered && state;
      if SEAM_WALLS && wall && near < 1e20 {
        wall = !inside(negative(ngs_before));
      }
      // 0: in material where the ray comes in; 1: looking for a crossing into
      // material (or out, if it began inside); 2: into material at c, looking
      // for the way out within THIN. (`near`: how far before the way in, in s,
      // the ray must have been out of material for that to be a wall; 1e30:
      // no matter.) 3: checking material at the cut, after the negative roots.
      phase = select(1u, 0u, wall);
      if CAN_CAP && cap_pending {
        phase = 3u;
      }
    }
    // One turn per crossing, plus a last one with no crossing to
    // resolve a pending wall. If there are more, look at those first.
    for (var i = 0u; i < 5u; i++) {
      if i == 4u && e_more {
        break;
      }
      let have = i < e_n;
      let s = select(select(e_s.z, e_s.w, i >= 3u), select(e_s.x, e_s.y, i == 1u), i < 2u);
      let q = select(select(e_q.z, e_q.w, i >= 3u), select(e_q.x, e_q.y, i == 1u), i < 2u);
      if CAN_CAP && phase == 3u {
        if !(have && s < thin) && state {
          start_in = true;
          return 0.0;
        }
        if s >= 0.0 && !state {
          phase = 1u;
        }
      }
      if phase == 2u && !(have && s - c < thin) {
        // No way out within THIN: a wall.
        if c >= 1.0 + WIN {
          return 9.0; // past this box: the next one's to report
        }
        if NEED_NORMAL {
          which = surface(first >> 3u);
          leaving = false;
        }
        return c;
      }
      if phase == 0u && !(have && s < thin) {
        // In material where the ray comes in, and still in it THIN on: that
        // point is the answer (the box before may not have said so:
        // near-real's seam rule).
        if NEED_NORMAL {
          which = surface(nearest);
          leaving = false;
        }
        return 0.0;
      }
      if !have {
        return 9.0;
      }
      // The crossing turns its part's sign.
      ng = turned(ng, (q >> 3u) | (((q >> 1u) & 3u) << 5u));
      let nb = negative(ng);
      if nb == bits {
        continue;
      }
      bits = nb;
      let now = inside(bits);
      if CAN_CAP && phase == 3u {
        state = now;
        if s >= 0.0 && !now {
          phase = 1u;
        }
      } else if phase == 0u {
        if !now { // the material ended within THIN of the way in: passed
          state = false;
          phase = 1u;
        }
      } else if phase == 2u {
        if !now { // out again within THIN: a sheet, passed
          phase = 1u;
        }
      } else if now != state {
        if state { // the ray began in this box, in material: the way out
          if NEED_NORMAL {
            which = surface(q >> 3u);
            leaving = true;
          }
          return s;
        }
        c = s;
        first = q;
        phase = 2u;
      }
    }
    // Keep the signs reached so far and resume after the fourth root.
    from_s = e_s.w;
    from_q = e_q.w;
  }
  return 9.0;
}

fn grad_quadric(base: u32, nz: u32, um: u32, us: u32, p: vec3f) -> vec3f {
  var g = vec3f(
    unit_coeff(base, nz, um, us, 2u),
    unit_coeff(base, nz, um, us, 4u),
    unit_coeff(base, nz, um, us, 8u));
  if ((nz | um) & 112u) != 0u {
    g += 2.0 * vec3f(
      unit_coeff(base, nz, um, us, 16u),
      unit_coeff(base, nz, um, us, 32u),
      unit_coeff(base, nz, um, us, 64u)) * p;
  }
  if ((nz | um) & 896u) != 0u {
    let mxy = unit_coeff(base, nz, um, us, 128u);
    let mxz = unit_coeff(base, nz, um, us, 256u);
    let myz = unit_coeff(base, nz, um, us, 512u);
    g += vec3f(mxy * p.y + mxz * p.z, mxy * p.x + myz * p.z, mxz * p.x + myz * p.y);
  }
  return g;
}
// The crossed surface's own slope at h (grid units about the anchor).
fn slope_of(r: u32, h: vec3f) -> vec3f {
  let kind = r >> 30u;
  let at = r & 0x3fffffffu;
  var base = at + 1u;
  var nz = 0u;
  var um = 0u;
  var us = 0u;
  var flip = false;
  var fold_k = 0.0;
  var fold_g = vec3f(0.0);
  let hdr = surf_u32(at);
  if kind == 0u {
    nz = hdr & 15u;
    um = (hdr >> 4u) & 15u;
    us = (hdr >> 8u) & 15u;
  } else if kind == 1u {
    nz = hdr & 1023u;
    um = (hdr >> 10u) & 1023u;
    us = (hdr >> 20u) & 1023u;
  } else if kind == 2u {
    // On the surface the slope of p + k sqrt(q) is Q's, turned by k's sign.
    base = at + 1u + countOneBits(hdr & 15u);
    nz = (hdr >> 4u) & 1023u;
    flip = (hdr & 16384u) != 0u;
  } else {
    fold_g = vec3f(surf_at(at + 12u), surf_at(at + 13u), surf_at(at + 14u));
    let side = surf_at(at + 11u) + dot(fold_g, h);
    let k = bitcast<f32>(hdr);
    fold_k = select(k, -k, side < 0.0);
    nz = 1023u;
  }
  var g = grad_quadric(base, nz, um, us, h);
  if flip {
    g = -g;
  }
  return g + fold_k * fold_g;
}

fn safe_inv(d: vec3f) -> vec3f {
  let tiny = vec3f(1e-20);
  return 1.0 / select(d, select(tiny, -tiny, d < vec3f(0.0)), abs(d) < tiny);
}

var<private> best: f32;
var<private> res: Hit;
// `DEFER_NORMAL` (the eye's passes, which want the normal of the hit that
// stands alone): a box's hit (try_box) notes where its slope is to be had
// (`win_*`), and `finish_normal` gives `res` it once the walk is done. Every
// other hit, its normal given, says there is none to give.
var<private> win_need_normal: bool = false;
var<private> win_which: u32 = 0u;
var<private> win_h: vec3f = vec3f(0.0);
var<private> win_leaving: bool = false;

// Pairs of singles. A point of a ray is the eye plus a direction times a
// distance: with the eye 10 m off, or a body 4 m across, those are two
// numbers in the thousands of grid units whose sum is wanted to a ten
// millionth of a box, and single precision keeps seven digits. So the eye, the direction and the point where the ray
// comes into a body are each kept as two singles, the second what the first
// rounds away, and only where the box's own anchor is taken off is the sum
// made one number again: from there on every number is the size of the box.
// (The matrices and the eye are split in double when the camera is set:
// scene.rs, `set_eye`.)
var<private> zero: u32;      // 0, read from a buffer: a compiler cannot know it
var<private> dg_lo: vec3f;   // what the direction in a body's grid units rounds away,
var<private> o1_lo: vec3f;   // and what the point the walk starts from does

// x, rounded to a single here and now, and nothing a compiler can see
// through. It may otherwise carry a product straight into the sum after it,
// unrounded (one fused step), or tidy (a + b) - a into b; the sums below
// are exact only if every step is done as written and rounded on its own.
// (Measured: without this the Radeon's compiler left a body 4 m across
// 1.3 micrometres out, as if the pairs were not there.)
fn rnd(x: f32) -> f32 {
  return bitcast<f32>(bitcast<u32>(x) ^ zero);
}
// a + b: the rounded sum, and exactly what the rounding lost (Knuth).
fn two_sum(a: f32, b: f32) -> vec2f {
  let s = rnd(a + b);
  let bb = rnd(s - a);
  return vec2f(s, rnd(rnd(a - rnd(s - bb)) + rnd(b - bb)));
}
// The same where a is the larger (Dekker).
fn tidy(a: f32, b: f32) -> vec2f {
  let s = rnd(a + b);
  return vec2f(s, rnd(b - rnd(s - a)));
}
// a as two halves of 12 digits each (Veltkamp), whose products are exact.
fn halves(a: f32) -> vec2f {
  let c = rnd(4097.0 * a);
  let hi = rnd(c - rnd(c - a));
  return vec2f(hi, rnd(a - hi));
}
// a * b: the rounded product, and exactly what the rounding lost. Where
// the GPU's fused multiply-add is exact (`//F:`; frame.rs asks it at the
// start: `fused`) that is one step; elsewhere (`//D:`) Dekker's sum of the
// halves' products. (On the GB10 the fused form takes the lit frame's
// first pass from 14.0 to 12.2 ms.)
fn two_prod(a: f32, b: f32) -> vec2f {
  let p = rnd(a * b);
//F:   return vec2f(p, fma(a, b, -p));
//D:   let x = halves(a);
//D:   let y = halves(b);
//D:   return vec2f(p, rnd(rnd(rnd(rnd(rnd(x.x * y.x) - p) + rnd(x.x * y.y)) + rnd(x.y * y.x)) + rnd(x.y * y.y)));
}
fn pair_add(a: vec2f, b: vec2f) -> vec2f {
  let s = two_sum(a.x, b.x);
  return tidy(s.x, rnd(s.y + rnd(a.y + b.y)));
}
fn pair_times(a: vec2f, b: f32) -> vec2f {
  let p = two_prod(a.x, b);
  return tidy(p.x, rnd(p.y + rnd(a.y * b)));
}
// Sums of numbers under NEAR grid units are left to single precision,
// which loses up to a ten-thousandth of a unit of them (a unit is a body's
// smallest box: 0.02 to 0.1 micrometres on a 1,155-body robot). In pairs a box cost
// the GB10 up to twice the time (README, "The far eye"); with 64 units
// instead of 1,024 the pairs were still used 4 mm from a wall, because a
// box's anchor alone is up to 55 units from it.
const NEAR: f32 = 1024.0;
// A point's coordinate (a pair) plus a direction's (a pair) times a
// distance, less a whole number near it: one single, good to its last digit.
fn along_ray(o: vec2f, dir: vec2f, t: f32, less: f32) -> f32 {
  let p = pair_add(o, pair_times(dir, t));
  return rnd(p.x - less) + p.y;
}

// A detail cell's entire diagonal must fit within 1.5 pixels. At axial
// depth z one pixel spans 2*scale*z/height. Foreshorten once more for
// the radial direction off axis. Use the near side and physical units,
// not the clipped ray span (even a large cell can be grazed).
fn tiny_cell(ii: u32, size: i32, t: f32, d: vec3f, lo: vec3f, prog: u32) -> bool {
  let I = &insts[ii];
  let cosine = dot(d, cam.fwd.xyz);
  let limit = 3.0 * cam.scale * t * cosine * cosine / f32(cam.height);
  let extent = f32(size) * I.unit.xyz;
  if I.unit.w != 0.0 || dot(extent, extent) >= limit * limit {
    return false;
  }
  // The entry face in world space, as for an ordinary hit. No pending
  // slope from a farther fitted surface may replace this normal.
  let row = select(select(I.m2.xyz, I.m1.xyz, lo.y >= lo.z), I.m0.xyz, lo.x >= max(lo.y, lo.z));
  let n = normalize(row) * select(1.0, -1.0, dot(row, d) > 0.0);
  best = t;
  win_need_normal = false;
  res = Hit(t, n.x, n.y, n.z, i32(prog), i32(ii));
  return true;
}

// One box of one instance: clip the ray to it, solve, keep a nearer hit.
// o1 is a point of the ray in the body's grid units and t0 its distance
// from the eye; `word` is the box's leaf word, bmin its low corner.
fn try_box(ii: u32, word: u32, bmin: vec3i, o1: vec3f, t0: f32, came_in: f32, dg: vec3f, inv: vec3f, d: vec3f) -> bool {
  let I = &insts[ii];
  let bsz = vec3i(1 << ((word >> 28u) & 7u));
  var A = I.anchor.xyz;
  if I.la != 255u {
    let asz = i32(1u << (2u * I.la));
    A = vec3f((bmin & vec3i(~(asz - 1))) + vec3i(asz / 2));
  }
  // The box about its anchor: whole numbers. The ray's distances to its
  // faces say whether it meets the box and through which face.
  // (In a moving picture's passes, `FAST_F32`, in singles alone.)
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
  if !(tf >= max(te, clip_t - t0)) || ((!CAN_CAP || !cap_pending) && t0 + te >= best) {
    return false;
  }
  solves++;
  // Where the ray comes in: the walk's point plus the direction times the
  // distance to the box, in pairs of singles, about the box's anchor. Its
  // distance is only known to the rounding of large numbers, which moves
  // the point along the ray, not off it; and it is put on the face it came
  // through exactly. From there on every number is the size of the box.
  let forward = dg >= vec3f(0.0);
  // (From where the ray begins: its start, or the cut, `clip_t`.)
  let outside = te > clip_t - t0 || (t0 == came_in && came_in > 0.0 && clip_t <= came_in);
  te = max(te, clip_t - t0);
  var x = h0 + dg * te;
  if !FAST_F32 && max(max(abs(h0.x), abs(h0.y)), abs(h0.z)) + abs(te) * max(max(abs(dg.x), abs(dg.y)), abs(dg.z)) > NEAR {
    // (Only where the two numbers are large enough for a single sum to
    // lose anything: in pairs a box costs the GB10 up to twice the time.)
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
//COARSE:   // The floor's map (lit/ground.wgsl) in the desktop viewer: a box smaller than
//COARSE:   // a texel holds the surface as near as the map can say, where nothing cuts it.
//COARSE:   // A ray straight up a lead screw's thread solved every box of it, and the map
//COARSE:   // waited 7 ms for a dozen such rays.
//COARSE:   let side = f32(bsz.x) * I.unit.xyz;
//COARSE:   let texel = ground_map.half / 128.0;
//COARSE:   if I.unit.w == 0.0 && dot(side, side) < texel * texel && all(lit.slice.xyz == vec3f(0.0)) {
//COARSE:     best = t0 + te;
//COARSE:     res = Hit(best, 0.0, 0.0, 1.0, i32(prog), i32(ii));
//COARSE:     return true;
//COARSE:   }
  let w0 = geo_word(prog);
  // A thread can be fitted (a Boolean sweep over several surfaces), or
  // marched inline or in a separate pass. Never fill an unowned/refused
  // cell, a deforming window, a cut, or the view from inside a body.
  if FAST_F32 && EYE_RAY && !SEAM_WALLS && outside && came_in > 0.0 && all(cap_n == vec3f(0.0)) {
    var detail = (w0 & 63u) > 1u;
    if (w0 & 0xffffu) == 512u {
//Q:       detail = (geo_word(prog + 1u) & 0x80000000u) != 0u;
//K:       let id = geo_word(prog + 1u);
//K:       detail = (id & 0x80000000u) != 0u && changing_mine(id & 0x7fffffffu);
    }
    if detail && tiny_cell(ii, bsz.x, t0 + te, d, lo, prog) {
//K:       changing_at.w = -1.0;
      return true;
    }
  }
//K:   if (w0 & 0xffffu) == 512u && (geo_word(prog + 1u) & 0x80000000u) != 0u {
//K:     // A box of a part drawn from its formula (src/shapes.rs): the formula,
//K:     // made shader code, marched here in the walk (`changing_cross`), so the
//K:     // ray stops at its first crossing. Refused by the work bound, `halt`
//K:     // says so and the body is walked again.
//K:     let rec = prog;
//K:     // (The first box past the cut: marched as come into from outside so
//K:     // a sample inside material at its start can report the cut.
//K:     // One another group's pass marches is that pass's to say.)
//K:     let capped = cap_pending;
//K:     cap_pending = false;
//K:     if capped && clip_t >= best {
//K:       return false;
//K:     }
//K:     // (A box of a formula another group's pass marches: passed here.)
//K:     if !changing_mine(geo_word(rec + 1u) & 0x7fffffffu) {
//K:       return false;
//K:     }
//K:     let pm = I.lo.xyz + (A + x) * I.unit.xyz;
//K:     let md = dg * I.unit.xyz;
//K:     let far = max(best - (t0 + te), 0.0);
//K:     // A zero search distance still tests the start for a cap. Keep the
//K:     // box's end so shallow-cap confirmation uses the right formula.
//K:     let search = select(min(span, far), span, capped);
//K:     // (A ray that starts inside the body's bounds, `came_in == 0`, may already be in solid
//K:     // material when it crosses an internal brick face — e.g. flying inside a belt; only
//K:     // treat brick faces as `entered` surface seams when the ray entered from outside the
//K:     // body's bounds or on a slice cap, so interior rays step cleanly to the true exit wall.)
//K:     cross_begin(rec, pm, md, search, (outside && (!EYE_RAY || came_in > 0.0) && seam && !seam_walls) || capped, far);
//K:     cross_tin = t0 + te;
//K:     loop {
//K:       if cross_turn() {
//K:         break;
//K:       }
//K:     }
//K:     if capped && cross_started_in && cross_result == 0.0 && halt == 0u {
//K:       if changing_unsure { unsure_from = min(unsure_from, clip_t); }
//K:       changing_at.w = -1.0;
//K:       return cap_hit(ii, rec);
//K:     }
//K:     if capped && changing_defer { defer_from = min(defer_from, clip_t); }
//K:     return cross_end(ii, d);
//K:   }
//Q:   if (w0 & 0xffffu) == 512u && (geo_word(prog + 1u) & 0x80000000u) != 0u {
//Q:     // A box of a part drawn from its formula, marched in a pass of its
//Q:     // own (lit/formula_walk.wgsl): noted, and the walk goes on as far as
//Q:     // the next such box.
//Q:     // (The first box past the cut is marched as come into from outside
//Q:     // and marked: in material at its start, the hit is the cut's.)
//Q:     // (See `//K:` above: an eye ray starting inside the body's bounds does not treat
//Q:     // internal brick faces as `entered` surface seams, preventing inside-belt voxel tearing.)
//LIVE:     // (None of the part where the ray goes through it now: passed, the ray outside the part there.)
//LIVE:     if f_empty(ii, bmin, bsz.x, x - blo, D) {
//LIVE:       cap_pending = false;
//LIVE:       return false;
//LIVE:     }
//Q:     park_offer(ii, prog, t0 + te, I.lo.xyz + (A + x) * I.unit.xyz, span, (outside && (!EYE_RAY || came_in > 0.0) && seam && !seam_walls) || cap_pending, cap_pending);
//Q:     cap_pending = false;
//Q:     return false;
//Q:   }
  if (w0 & 0xffffu) == 512u {
//AO:     if (geo_word(prog + 1u) & 0x80000000u) != 0u {
//AO:       // The same cap test as the inline march. A formula the ray can
//AO:       // pay for needs the interpreter, so retry that pixel in full.
//AO:       let capped = cap_pending;
//AO:       cap_pending = false;
//AO:       if !(capped && clip_t >= best) {
//AO:         halt = select(STOPPED, DEFER, (w0 >> 16u) <= budget - spent);
//AO:       }
//AO:     }
//GROUND:     // Only approximate a static surface on an uncut floor. A time window can
//GROUND:     // precede the part, and a slice can keep empty space inside a cell.
//GROUND:     if I.unit.w == 0.0 && all(lit.slice.xyz == vec3f(0.0)) && (geo_word(prog + 1u) & 0x80000000u) != 0u && t0 + te < best {
//GROUND:       best = t0 + te;
//GROUND:       res = Hit(best, 0.0, 0.0, 1.0, i32(prog), i32(ii));
//GROUND:       return true;
//GROUND:     }
    return false; // (a refused box where none marches it: passed)
  }
  var near = 1e30;
  if SEAM_WALLS && seam_walls {
    // (Come in through the body's bounds: nothing of it is before.)
    let k = select(select(2u, 1u, lo.y >= lo.z), 0u, lo.x >= lo.y && lo.x >= lo.z);
    let face = x[k] + A[k];
    if face != 0.0 && face != I.n[k] {
      // (Past the window, WIN before the box, at least.)
      near = max(SEAM_NEAR / max(span, 1e-20), 2.0 * WIN);
    }
  }
  let s = solve_w0(prog, w0, x, D, outside && seam, near);
  if CAN_CAP && cap_pending && halt == 0u {
    // (The first box past the cut: in material where the ray begins in it,
    // the ray began in the body's material.)
    cap_pending = false;
    if start_in {
      return cap_hit(ii, prog);
    }
  }
  if s > 2.0 {
    return false;
  }
  let t = t0 + te + s * span;
  if t >= best {
    return false;
  }
  best = t;
  if NEED_NORMAL && DEFER_NORMAL {
    win_need_normal = true;
    win_which = which;
    win_h = x + D * s;
    win_leaving = leaving;
    res = Hit(t, 0.0, 0.0, 0.0, i32(prog), i32(ii));
  } else if NEED_NORMAL {
    let g = slope_of(which, x + D * s);
    var nw = I.m0.xyz * g.x + I.m1.xyz * g.y + I.m2.xyz * g.z;
    let len = length(nw);
    if len > 0.0 {
      nw = nw / len;
      if (dot(nw, d) > 0.0) != leaving {
        nw = -nw;
      }
    } else {
      nw = -normalize(d);
    }
    res = Hit(t, nw.x, nw.y, nw.z, i32(prog), i32(ii));
  } else {
    res = Hit(t, 0.0, 0.0, 0.0, i32(prog), i32(ii));
  }
  return true;
}

// The ray began in the material of body `ii` at the cut: its hit is there.
fn cap_hit(ii: u32, cell: u32) -> bool {
  best = clip_t;
  res = Hit(clip_t, cap_n.x, cap_n.y, cap_n.z, i32(cell), i32(ii));
  win_need_normal = false;
  return true;
}

// The normal of a hit on a rod of a strand (strands.rs), which turns by `lo.w - 1` towards its -y from end to end:
// turned as the bend it stands for is there.
fn bent(ii: u32, n: vec3f, t: f32, d: vec3f) -> vec3f {
  let I = &insts[ii];
  let turn = I.lo.w - 1.0;
  if turn <= 0.0 {
    return n;
  }
  let along = (I.m0.w + dot(I.m0.xyz, ray_from + d * t)) / I.n.x - 0.5;
  return normalize(n + normalize(I.m0.xyz) * (dot(n, normalize(I.m1.xyz)) * turn * along));
}

// The normal of a box's hit (try_box) put off to the walk's end
// (`DEFER_NORMAL`): the same numbers as try_box's own.
fn finish_normal(d: vec3f) {
  if !DEFER_NORMAL || !win_need_normal || res.inst < 0 {
    return;
  }
  win_need_normal = false;
  let I = &insts[u32(res.inst)];
  let g = slope_of(win_which, win_h);
  var nw = I.m0.xyz * g.x + I.m1.xyz * g.y + I.m2.xyz * g.z;
  let len = length(nw);
  if len > 0.0 {
    nw = nw / len;
    if (dot(nw, d) > 0.0) != win_leaving {
      nw = -nw;
    }
  } else {
    nw = -normalize(d);
  }
  nw = bent(u32(res.inst), nw, res.t, d);
  res = Hit(res.t, nw.x, nw.y, nw.z, res.cell, res.inst);
}

// The ray is followed a slice of distance at a time, every body within the
// slice before any body beyond it. A body's bounds say where its boxes
// may be, not where they are: followed a body at a time, a ray walked
// right through the first body whose bounds it was in, far past the wall
// another body had for it a few millimetres on, and most of a close-up's
// time went on boxes behind its picture (README, "Light frames").
// (As they start, a body is followed whole: a program that goes through
// the bodies its own way, as the lit frame does, need not know of slices.)
var<private> slice_from: f32 = 0.0;
var<private> slice_to: f32 = 1e30;
var<private> cut: u32;       // how many bodies' walks were cut at the slice's end

// Where a ray is inside a node of the instances' tree: in and out.
//K: // A box of a part drawn from its formula (try_box), its march done:
//K: // true where what it found is the ray's hit (`res`, its normal given by
//K: // `changing_normal` once the walk is done). Refused by the work bound,
//K: // `halt` says so and the body is walked again.
//K: var<private> cross_tin: f32;
//K: fn cross_end(ii: u32, d: vec3f) -> bool {
//K:   let s = cross_result;
//K:   let rec = cb_rec;
//K:   let span = cb_span;
//K:   if changing_unsure && s >= 0.0 {
//K:     unsure_from = min(unsure_from, cross_tin);
//K:   }
//K:   if cross_band >= 0.0 && s >= 0.0 {
//K:     band_from = min(band_from, cross_tin + cross_band);
//K:   }
//K:   if changing_defer && s >= 0.0 {
//K:     // (Left by the quick march to a later round's proving one: nothing
//K:     // past it is wanted, a hit there would not be the answer.)
//K:     defer_from = min(defer_from, cross_tin);
//K:     best = min(best, defer_from);
//K:   }
//K:   if s < 0.0 || s > 1.0 {
//K:     return false;
//K:   }
//K:   // (The depth, its rounding carried: unsure past DEPTH_ROUNDING.)
//K:   let dd = depth_of(cross_tin, cross_hit);
//K:   let t = dd.x;
//K:   if t >= best {
//K:     return false;
//K:   }
//K:   if dd.y > DEPTH_ROUNDING {
//K:     unsure_from = min(unsure_from, t);
//K:   }
//K:   best = t;
//K:   res = Hit(t, 0.0, 0.0, 1.0, i32(rec), i32(ii));
//K:   win_need_normal = false;
//K:   changing_at = vec4f(cb_p + cb_md * cross_hit, t);
//K:   changing_rec = rec;
//K:   return true;
//K: }
//K: // Where the hit of a part drawn from its formula is (the body's
//K: // millimetres) and how far: try_box.
//E: //K: @group(0) @binding(18) var<storage, read_write> kcarry: array<vec2f>;
//K: var<private> changing_at: vec4f = vec4f(0.0, 0.0, 0.0, -1.0);
//K: var<private> changing_rec: u32 = 0xffffffffu;
//K: // The ray's hit, if a part drawn from its formula's (try_box), given its
//K: // normal: the formula's slope there, turned out of its body. Once a walk
//K: // is done, by whoever wants it.
//K: fn changing_normal(d: vec3f) {
//K:   if res.cell != i32(changing_rec) || res.inst < 0 || res.t != changing_at.w {
//K:     return;
//K:   }
//K:   let rec = u32(res.cell);
//K:   let I = &insts[u32(res.inst)];
//K:   let g = changing_slope(geo_word(rec + 1u) & 0x7fffffffu, changing_at.xyz, geo_word(rec + 2u)).yzw * I.unit.xyz;
//K:   var nw = I.m0.xyz * g.x + I.m1.xyz * g.y + I.m2.xyz * g.z;
//K:   let len = length(nw);
//K:   if len > 0.0 {
//K:     nw = nw / len;
//K:   } else {
//K:     nw = -normalize(d);
//K:   }
//K:   res = Hit(res.t, nw.x, nw.y, nw.z, res.cell, res.inst);
//K: }

fn reach(node: u32, eye: vec3f, winv: vec3f) -> vec2f {
  let nd = tlas_node(node);
  let ta = (nd.lo - eye) * winv;
  let tb = (nd.hi - eye) * winv;
  let lo = min(ta, tb);
  let hi = max(ta, tb);
  return vec2f(max(max(max(lo.x, lo.y), lo.z), 0.0), min(min(hi.x, hi.y), hi.z));
}

fn pair_sum3(x: vec2f, y: vec2f, z: vec2f) -> vec2f {
  return pair_add(pair_add(x, y), z);
}

// A row of a matrix (a pair a number) times the ray's direction: a pair.
fn pair_dot(m: vec3f, m_lo: vec3f, d: vec3f) -> vec2f {
  return pair_sum3(pair_times(vec2f(m.x, m_lo.x), d.x), pair_times(vec2f(m.y, m_lo.y), d.y), pair_times(vec2f(m.z, m_lo.z), d.z));
}

// pair_add with a zero pair on either side. Adding zero loses no
// high bits in two_sum, but the low part still needs renormalizing.
fn add_zero(p: vec2f) -> vec2f {
  return tidy(rnd(p.x + 0.0), rnd(p.y + 0.0));
}

// Transform a ray using both halves of the instance matrix. Test all
// off-diagonal terms for exact zero, ignoring only the sign bit.
fn map_ray(ii: u32, d: vec3f) -> mat3x2f {
  let I = &insts[ii];
  let off = bitcast<vec2u>(I.m0.yz) | bitcast<vec2u>(I.m1.xz) | bitcast<vec2u>(I.m2.xy);
  let low = bitcast<vec2u>(I.s0.yz) | bitcast<vec2u>(I.s1.xz) | bitcast<vec2u>(I.s2.xy);
  if any(((off | low) << vec2u(1u)) != vec2u(0u)) {
    return mat3x2f(
      pair_dot(I.m0.xyz, I.s0.xyz, d),
      pair_dot(I.m1.xyz, I.s1.xyz, d),
      pair_dot(I.m2.xyz, I.s2.xyz, d));
  }
  // Match (x + y) + z: the x and y products pass through both sums,
  // the z product only through the last.
  let x = pair_times(vec2f(I.m0.x, I.s0.x), d.x);
  let y = pair_times(vec2f(I.m1.y, I.s1.y), d.y);
  let z = pair_times(vec2f(I.m2.z, I.s2.z), d.z);
  return mat3x2f(
    add_zero(add_zero(x)),
    add_zero(add_zero(y)),
    add_zero(z));
}

fn oct_half_mask(h: u32) -> u32 {
  let m0 = select(0u, 0x00330033u, (h & 1u) != 0u);
  let m1 = select(0u, 0x00cc00ccu, (h & 2u) != 0u);
  let m2 = select(0u, 0x33003300u, (h & 4u) != 0u);
  let m3 = select(0u, 0xcc00cc00u, (h & 8u) != 0u);
  return m0 | m1 | m2 | m3;
}

fn rank64(mlo: u32, mhi: u32, bit: u32) -> u32 {
  let mask = (1u << (bit & 31u)) - 1u;
  let word = select(mhi, mlo, bit < 32u);
  return countOneBits(word & mask) + select(0u, countOneBits(mlo), bit >= 32u);
}

// Decode an occupied slot. Solid and transparent walks use the same brick format.
fn brick_child(cur_word: u32, cur_mlo: u32, cur_mhi: u32, bit: u32) -> u32 {
  let cur_node = cur_word & 0x3fffffffu;
  let packed = (cur_word & 0x40000000u) != 0u;
  let rank = rank64(cur_mlo, cur_mhi, bit);
  // Fetch the child or the packed node's header in one read across lanes.
  var kid = tree_at(cur_node + 2u + select(rank, 0u, packed));
  if packed {
    let om = kid;
    if (om & 0x600u) != 0u {
      let psh = (om >> 9u) - 1u;
      let per_w_mask = (32u >> psh) - 1u;
      let idx_w = om & 15u;
      let pw = tree_at(cur_node + 3u + (rank >> (5u - psh)));
      let pi = (pw >> ((rank & per_w_mask) << psh)) & ((1u << (1u << psh)) - 1u);
      kid = tree_at(cur_node + 3u + idx_w + pi);
    } else if (om & 256u) == 0u {
      let oct = ((bit >> 1u) & 1u) | ((bit >> 2u) & 2u) | ((bit >> 3u) & 4u);
      if ((om >> oct) & 1u) != 0u {
        kid = tree_at(cur_node + 3u + countOneBits(om & ((1u << oct) - 1u)));
      } else {
        let rlo = cur_mlo & ~oct_half_mask(om & 15u);
        let rhi = cur_mhi & ~oct_half_mask((om >> 4u) & 15u);
        kid = tree_at(cur_node + 3u + countOneBits(om & 255u) + rank64(rlo, rhi, bit));
      }
    } else {
      kid = tree_at(cur_node + 3u);
    }
  }
  return kid;
}

// Pick the first face crossed, preferring x then y on ties. Keep the axis
// as a mask so neither walk needs to index the cell coordinates dynamically.
struct BrickExit {
  t: f32,
  axis: vec3<bool>,
  next: i32,
  limit: i32,
  changed: u32,
}
fn brick_exit(tv: vec3f, c: vec3i, next: vec3i, top: vec3i) -> BrickExit {
  let y = tv.y < tv.x;
  let xy = select(tv.x, tv.y, y);
  let z = tv.z < xy;
  let old = select(select(c.x, c.y, y), c.z, z);
  let nw = select(select(next.x, next.y, y), next.z, z);
  let limit = select(select(top.x, top.y, y), top.z, z);
  return BrickExit(select(xy, tv.z, z), vec3<bool>(!y & !z, y & !z, z), nw, limit, u32(old ^ nw));
}

// Each lane owns one column beside its scene stack. The solid and clear
// walks use it in turn, saving a parent only when descending from it.
// Where the formula interpreter needs that space, keep the path private.
var<private> f_lane: u32 = 0u;
var<workgroup> brick_nodes: array<u32, select(1u, GROUP_SIZE * BRICK_DEPTH, STACK_SHARED)>;

// One instance: step through its tree of 4 x 4 x 4 blocks, front to back,
// from where the slice starts to where it ends.
fn instance(ii: u32, d: vec3f) {
  let I = &insts[ii];
//CACHE:   if ground_reuse && I.lo.w == 0.0 { return; }
  // The ray in the body's grid units, direction and eye: as pairs at rest,
  // in singles alone in a moving picture's passes (`FAST_F32`), whose boxes
  // are then met only to the rounding of large numbers.
  var dg: vec3f;
  var og: vec3f;
  var dx: vec2f;
  var dy: vec2f;
  var dz: vec2f;
  var og_lo: vec3f;
  if FAST_F32 {
    dg = vec3f(dot(I.m0.xyz, d), dot(I.m1.xyz, d), dot(I.m2.xyz, d));
    og = vec3f(I.m0.w, I.m1.w, I.m2.w);
    if (!EYE_RAY || cam.eye.w > 0.0) && any(ray_from != vec3f(0.0)) {
      og += vec3f(dot(I.m0.xyz, ray_from), dot(I.m1.xyz, ray_from), dot(I.m2.xyz, ray_from));
    }
  } else {
    // First the bounds in singles, padded past anything their rounding
    // could move them (the eye 71 m off, a ray along a face): a ray they
    // miss, the pairs below miss too, and costs none of their work.
    let dg_f = vec3f(dot(I.m0.xyz, d), dot(I.m1.xyz, d), dot(I.m2.xyz, d));
    var og_f = vec3f(I.m0.w, I.m1.w, I.m2.w);
    let m_l1 = vec3f(dot(abs(I.m0.xyz), vec3f(1.0)), dot(abs(I.m1.xyz), vec3f(1.0)), dot(abs(I.m2.xyz), vec3f(1.0)));
    var from_pad = vec3f(0.0);
    if (!EYE_RAY || cam.eye.w > 0.0) && any(ray_from != vec3f(0.0)) {
      og_f += vec3f(dot(I.m0.xyz, ray_from), dot(I.m1.xyz, ray_from), dot(I.m2.xyz, ray_from));
      from_pad = 1e-5 * m_l1 * (abs(ray_from.x) + abs(ray_from.y) + abs(ray_from.z));
    }
    let pad_base = vec3f(1e-4) * (abs(og_f) + I.n.xyz + vec3f(1.0)) + from_pad;
    // (Along an axis the ray all but runs beside, its bounds say nothing of
    // when it comes in: only whether it is between them, below.)
    let np = abs(dg_f) > 1e-4 * m_l1;
    let inv_f = select(vec3f(1.0), vec3f(1.0) / dg_f, np);
    let ta_f = (-pad_base - og_f) * inv_f;
    let tb_f = (I.n.xyz + pad_base - og_f) * inv_f;
    let lo_f = select(vec3f(-1e30), min(ta_f, tb_f), np);
    let hi_f = select(vec3f(1e30), max(ta_f, tb_f), np);
    let t0_f = max(max(max(max(lo_f.x, lo_f.y), lo_f.z), 0.0), max(slice_from, clip_t)) * 0.999;
    let t1_f = min(min(hi_f.x, hi_f.y), hi_f.z) * 1.001;
    if !(t1_f > t0_f) || t0_f >= best {
      return;
    }
    let t_bound = max(min(t1_f, best), 0.0);
    let pad_p = pad_base + 2e-4 * m_l1 * t_bound;
    if any(!np & ((og_f < -pad_p) | (og_f > I.n.xyz + pad_p))) {
      return;
    }
    zero = bitcast<u32>(I.anchor.w);
    // (The eye, and from it to where this ray starts.)
    var ex = vec2f(I.m0.w, I.s0.w);
    var ey = vec2f(I.m1.w, I.s1.w);
    var ez = vec2f(I.m2.w, I.s2.w);
    let dir = map_ray(ii, d);
    dx = dir[0];
    dy = dir[1];
    dz = dir[2];
    if (!EYE_RAY || cam.eye.w > 0.0) && any(ray_from != vec3f(0.0)) {
      let offset = map_ray(ii, ray_from);
      ex = pair_add(ex, offset[0]);
      ey = pair_add(ey, offset[1]);
      ez = pair_add(ez, offset[2]);
    }
    dg = vec3f(dx.x, dy.x, dz.x);
    dg_lo = vec3f(dx.y, dy.y, dz.y);
    og = vec3f(ex.x, ey.x, ez.x);
    og_lo = vec3f(ex.y, ey.y, ez.y);
  }
  let inv = safe_inv(dg);
  let ta = -og * inv;
  let tb = (I.n.xyz - og) * inv;
  let lo = min(ta, tb);
  let hi = max(ta, tb);
  // (From where this slice starts, if the body was come into before it.)
  let came_in = max(max(max(lo.x, lo.y), lo.z), 0.0);
  let t0 = max(max(came_in, slice_from), clip_t);
  let t1 = min(min(hi.x, hi.y), hi.z);
  // (Distances from a far eye are only good to their seventh digit: a ray
  // that by them just misses the bounds is walked all the same, and the
  // boxes' own tests, which are exact, say what it meets.)
  if !(t1 * 1.000001 > t0) || t0 >= best {
    return;
  }
  if CAN_CAP {
    // (Cut inside the body's bounds: the first box met says whether the cut
    // is in its material.)
    cap_pending = capping && clip_t > came_in;
  }
  entered_insts += u32(came_in >= slice_from);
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
//LIVE:   // (A slot of the block that holds none of the part now is passed as one never held.)
//LIVE:   var live = f_live(ii, lvl, c);
  // Gather occupied slots before decoding them, then leaves before solving
  // them. Rays can reach each stage together after different numbers of
  // empty slots or descents. A zero size starts a block without advancing.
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
          if ((!CAN_CAP || !cap_pending) && t0 + te >= best) || te >= t1 - t0 {
            return;
          }
          if t0 + te >= slice_to {
            cut++; // the rest of this body is a later slice's
            return;
          }
          t = max(t, te);
          if u32(face.next) >= u32(face.limit) {
            return;
          }
          // Two bits per axis select the slot. Only a change above those
          // bits leaves this block and needs the common ancestor.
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
//LIVE:           if (face.changed >> (sh + 2u)) != 0u {
//LIVE:             live = f_live(ii, lvl, c);
//LIVE:           }
        }
        if guard >= MAXSTEPS {
          steps += 1u << 20u; // ran out of steps: counted, shown as a miss
          return;
        }
        guard++;
        steps++;
        if !spend(1u) {
          return; // out of work: the ray is drawn again with more
        }
        let sh = 2u * lvl;
        let s = (vec3u(c) >> vec3u(sh)) & vec3u(3u);
        bit = s.x | (s.y << 2u) | (s.z << 4u);
        var held = (((select(cur_mhi, cur_mlo, bit < 32u)) >> (bit & 31u)) & 1u) != 0u;
//LIVE:         held = held && (((select(live.y, live.x, bit < 32u)) >> (bit & 31u)) & 1u) != 0u;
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
//LIVE:       live = f_live(ii, lvl, c);
      bsz = vec3i(0);
    }
    bsz = vec3i(1 << ((kid >> 28u) & 7u));
    bmin = c & ~(bsz - vec3i(1));
    if try_box(ii, kid, bmin, o1, t0, came_in, dg, inv, d) {
      return; // boxes come front to back: the first hit is the nearest
    }
    if halt != 0u {
      return; // (the box not paid for: the walk stops at it)
    }
  }
}

// (//E: the frame's own entry point; a program with another leaves it out.)
//E: @compute @workgroup_size(8, 8)
//E: fn main(@builtin(global_invocation_id) gid: vec3u) {
//E:   if gid.x >= cam.width || gid.y >= cam.height {
//E:     return;
//E:   }
//E:   let i = gid.y * cam.width + gid.x;
//E:   let px = (2.0 * (f32(gid.x) + 0.5) / f32(cam.width) - 1.0) * cam.aspect * cam.scale;
//E:   let py = (1.0 - 2.0 * (f32(gid.y) + 0.5) / f32(cam.height)) * cam.scale;
//E:   let dd = cam.fwd.xyz + cam.right.xyz * px + cam.up.xyz * py;
//E:   let d = dd * (1.0 / sqrt(dot(dd, dd)));
//E:   best = 1e30;
//E:   unsure_from = 1e30;
//E:   band_from = 1e30;
//E:   res = Hit(3.4028234663852886e38, 0.0, 0.0, 0.0, -1, -1);
//E: //K:   // (Parts drawn from their formula are marched a group of formulas a
//E: //K:   // pass (shapes.rs `Moving::groups`, main.rs): each pass walks every
//E: //K:   // body, marches only its group's boxes, and starts from what the
//E: //K:   // passes before it found: the nearest hit, where a box was left
//E: //K:   // unsure, where a band began. The last one's answer is the ray's.)
//E: //K:   if K_GROUP > 0u {
//E: //K:     let h = hits[i];
//E: //K:     if h.cell >= 0 {
//E: //K:       res = h;
//E: //K:       best = h.t;
//E: //K:     }
//E: //K:     unsure_from = kcarry[i].x;
//E: //K:     band_from = kcarry[i].y;
//E: //K:   }
//E:   // The instances: a small tree of their bounds, the nearer child first
//E:   // (by where the ray comes into each), gone through once a slice. A slice starts where the last ended and
//E:   // is SLICE_GROW times as deep (the first: SLICE cells, from the first
//E:   // bounds the ray comes to). Where at most one body was cut at the end
//E:   // of the last, nothing competes with it until the next bounds start:
//E:   // the slice's depth is counted from there. A hit inside a finished
//E:   // slice is the nearest: every body has been followed that far.
//E:   let eye = cam.eye.xyz;
//E:   let winv = safe_inv(d);
//E:   var stack: array<u32, TREE_STACK>;
//E:   slice_from = 0.0;
//E:   slice_to = 0.0;
//E:   var deep = SLICE * lay.cell;
//E:   for (var slice = 0u; slice < 64u; slice++) {
//E:     cut = 0u;
//E:     var next = 1e30; // the nearest bounds that start beyond this slice
//E:     var sp = 0u;
//E:     var node = 0u;
//E:     // (The whole tree's bounds first; then every node is reached through
//E:     // its parent, which has looked at its bounds.)
//E:     let all = reach(0u, eye, winv);
//E:     var go = all.y * 1.000001 >= all.x && all.x < best && all.y >= slice_from;
//E:     if go && all.x >= slice_to {
//E:       next = all.x;
//E:       go = false;
//E:     }
//E:     while go {
//E:       let nd = tlas_node(node);
//E:       if nd.b == 0xffffffffu {
//E:         instance(nd.a, d);
//E:       } else {
//E:         // Both children: the nearer first, the other kept for later.
//E:         let ra = reach(nd.a, eye, winv);
//E:         let rb = reach(nd.a + 1u, eye, winv);
//E:         var a = ra.y * 1.000001 >= ra.x && ra.x < best && ra.y >= slice_from;
//E:         var b = rb.y * 1.000001 >= rb.x && rb.x < best && rb.y >= slice_from;
//E:         if a && ra.x >= slice_to {
//E:           next = min(next, ra.x);
//E:           a = false;
//E:         }
//E:         if b && rb.x >= slice_to {
//E:           next = min(next, rb.x);
//E:           b = false;
//E:         }
//E:         if a && b {
//E:           let swap = select(rb.x < ra.x || (rb.x == ra.x && d[nd.b & 3u] < 0.0), d[nd.b & 3u] < 0.0, BY_AXIS);
//E:           stack[sp] = nd.a + u32(!swap);
//E:           sp++;
//E:           node = nd.a + u32(swap);
//E:           continue;
//E:         } else if a || b {
//E:           node = nd.a + u32(b);
//E:           continue;
//E:         }
//E:       }
//E:       if sp == 0u {
//E:         break;
//E:       }
//E:       sp--;
//E:       node = stack[sp];
//E:     }
//E:     if best <= slice_to || (cut == 0u && next >= 1e30) {
//E:       break;
//E:     }
//E:     slice_from = slice_to;
//E:     slice_to = select(next, slice_to, cut > 1u) + select(1e30, deep, slice < SLICES);
//E:     deep *= SLICE_GROW;
//E:   }
//E: //K:   changing_normal(d);
//E: //K:   if !K_LAST {
//E: //K:     hits[i] = res;
//E: //K:     kcarry[i] = vec2f(unsure_from, band_from);
//E: //K:     return;
//E: //K:   }
//E:   // (Unsure: a hit's word with UNSURE_HIT; no hit, its instance -2.)
//E:   band_unsure(select(1e30, res.t, res.cell >= 0), false);
//E:   let unsure = unsure_from < 1e30 && (res.cell < 0 || unsure_from <= res.t);
//E:   hits[i] = Hit(res.t, res.nx, res.ny, res.nz, select(res.cell, res.cell | i32(UNSURE_HIT), unsure && res.cell >= 0), select(res.inst, -2, unsure && res.cell < 0));
//E: //S:   stats[i] = vec4u(steps, solves, entered_insts, tnodes);
//E: }
