// Which cells of a part that comes in windows hold any of it at this moment.
//
// A window's boxes hold all the part passes in its stretch of time (ink_open/bodies.rs), so a
// thin part that moves far, a cable of a harness, leaves nearly all of them empty at any one
// moment; and a ray that comes to an empty one waits a round of the march to learn it. So as the
// moment changes, each cell of the window's grid, and each of its 4 x 4 x 4 parts, is asked by
// the range of the part's whole formula there (`changing_range`, prelude.wgsl: outward rounded)
// whether any of the part can be in it. Only where the range is all past LIVE_NEAR is it empty:
// what is not proved is held. The walks pass what is empty (formula_walk.wgsl `f_live`, `f_empty`).
//
// From the top of the grid's tree down: a group a block of the layer (`live_layer`), a thread one of
// its 4 x 4 x 4 parts; the parts that may hold some are the next layer's groups (`flive_next`).
// Parts of other shapes may be asked by other passes, each over every block of the layer (`ranged_mine`,
// web/src/shaders.ts `rangesApart`).
struct LivePart {
  inst: u32,    // an instance of it: its window's grid
  formula: u32, // its whole formula
  at: u32,      // its first cell's place among all the parts'
  first: u32,   // its first block's group in the top layer
}
@group(0) @binding(55) var<storage, read> live_parts: array<LivePart>;

// Farther than the formula's value in singles is from its real one: a cell passed is one no
// sample of the march could have found any of the part in.
const LIVE_NEAR: f32 = 1e-3;

// The prelude's `iv_round`, wider and a tenth of the code: the ranges are nearly all calls of it, and
// with its rounding to the bit a harness's eleven cables took 13 s to compile. (A unit of `r` is at
// most 2^-23 of it: `n` of them, two each as there, and one and a bit for rounding here, a flush beside.
// Its ends fenced as there: else a compiler may take `out` from what an end is worked out of.)
fn iv_round(s: vec2f, n: vec2f, ab: f32) -> vec2f {
  let r = fz2(s);
  let out = abs(r) * ((2.0 * n + 1.5) * IV_U) + vec2f(ab + 2.0 * IV_TINY);
  let lo = r.x - out.x;
  let hi = r.y + out.y;
  return vec2f(select(min(lo, IV_BIG), IV_NEG_INF, !(lo >= -IV_BIG)), select(max(hi, -IV_BIG), IV_INF, !(hi <= IV_BIG)));
}

fn may_hold(k: u32, lo: vec3f, hi: vec3f) -> bool {
  // (A ray's point in the cell is worked out in singles: it may be this far outside.)
  let out = 1e-4 + 1e-6 * max(abs(lo), abs(hi));
  let a = lo - out;
  let b = hi + out;
  let r = changing_range(k, iv_coord(a.x, b.x), iv_coord(a.y, b.y), iv_coord(a.z, b.z), 0xffffffffu);
  return !(r.x > LIVE_NEAR);
}

// fctl's: how many layers are done, the blocks this one asks, and those noted for the next.
const F_LIVE_DONE: u32 = 11u;
const F_LIVE_HERE: u32 = 12u;
const F_LIVE_N: u32 = 13u;
const F_LIVE_ARGS: u32 = 284u; // (past F_NORM_ARGS')
const LIVE_ROW: u32 = 4096u;
// A block noted: its part, and its place in its layer (scene.ts `LIVE_MOST_WORDS`).
const LIVE_PLACE: u32 = 20u;

fn live_noted(layer: u32) -> u32 {
  return select(flay.live_cells, flay.live_blocks, layer == 1u);
}

var<workgroup> live_block: array<atomic<u32>, 2>;

@compute @workgroup_size(64)
fn flive(@builtin(workgroup_id) wg: vec3u, @builtin(local_invocation_index) lane: u32) {
  let layer = LIVE_LAYERS - 1u - atomicLoad(&fatom[F_LIVE_DONE]);
  let g = wg.x + LIVE_ROW * wg.y;
  var k = 0u;
  var place = 0u;
  let here = layer == LIVE_LAYERS - 1u || g < atomicLoad(&fatom[F_LIVE_HERE]);
  if layer == LIVE_LAYERS - 1u {
    while k + 1u < arrayLength(&live_parts) && live_parts[k + 1u].first <= g {
      k++;
    }
    place = g - live_parts[k].first;
  } else if here {
    let noted = fmem[live_noted(layer) + g];
    k = noted >> LIVE_PLACE;
    place = noted & ((1u << LIVE_PLACE) - 1u);
  }
  let part = live_parts[k];
  let own = here && ranged_mine(part.formula);
  let I = &insts[part.inst];
  let n = vec3u((*I).n.xyz);
  let b = live_grid(n, layer);
  let q = vec3u(place % b.x, (place / b.x) % b.y, place / (b.x * b.y));
  let c = 4u * q + vec3u(lane & 3u, (lane >> 2u) & 3u, lane >> 4u);
  let side = 0.25 * f32(1u << (2u * layer));
  let lo = vec3f(c) * side;
  if own && all(lo < vec3f(n)) {
    let hi = min(lo + side, vec3f(n));
    if may_hold(part.formula, (*I).lo.xyz + lo * (*I).unit.xyz, (*I).lo.xyz + hi * (*I).unit.xyz) {
      atomicOr(&live_block[lane >> 5u], 1u << (lane & 31u));
      if layer > 0u {
        let under = live_grid(n, layer - 1u);
        fmem[live_noted(layer - 1u) + atomicAdd(&fatom[F_LIVE_N], 1u)] = (k << LIVE_PLACE) | (c.x + under.x * (c.y + under.y * c.z));
      }
    }
  }
  workgroupBarrier();
  if own && lane == 0u {
    let at = live_word(part.at, n, layer, q);
    fmem[at] = atomicLoad(&live_block[0]);
    fmem[at + 1u] = atomicLoad(&live_block[1]);
  }
}

// Between two layers: the groups of the next.
@compute @workgroup_size(1)
fn flive_next() {
  let n = atomicLoad(&fatom[F_LIVE_N]);
  atomicStore(&fatom[F_LIVE_N], 0u);
  atomicStore(&fatom[F_LIVE_HERE], n);
  atomicAdd(&fatom[F_LIVE_DONE], 1u);
  fargs[F_LIVE_ARGS] = min(n, LIVE_ROW);
  fargs[F_LIVE_ARGS + 1u] = (n + LIVE_ROW - 1u) / LIVE_ROW;
  fargs[F_LIVE_ARGS + 2u] = 1u;
}
