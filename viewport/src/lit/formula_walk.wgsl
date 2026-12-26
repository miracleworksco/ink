// Parts drawn from their formula, marched in passes of their own (README,
// "Formulas in a pass of their own"). The walk of the boxes (the eye's and
// the lamp's passes, `//Q:` lines) runs no formula: where a ray comes to a
// box of such a part it notes the box and goes on, and the pixel waits.
// Then the march (formula_march.wgsl) runs the boxes of every waiting
// pixel, each box's stretch cut in as many pieces as the GPU has threads
// to spare, all at once in passes of small shaders; and a last pass
// settles each pixel or puts it back for another round of the walk, which
// passes every box marched before.
//
// Which boxes a round marches: of the boxes of formula parts the ray comes
// to that no earlier round marched, the first few by (earliest possible
// hit, box entry, instance, record). A cap can hit at the cut, before its
// box entry. The first box left out bounds the walk and settling (`q`).
// How many: F_KFIRST in the first round, twice as many each round after,
// as far as the boxes' room (`fbox`) holds for every pixel the round walks,
// at most F_KMOST. Room is handed out to a pixel at the first such box it
// comes to; where there is none left, the pixel keeps none this round and
// is walked again in the next (a round's waiting pixels hold room, not
// every pixel of the picture).

// What a pixel's rounds know (a slot each pixel of a submission's set; 36
// bytes, frame.rs `FormulaJob`).
struct FJob {
  q: f32,        // nearest possible hit of a box not kept (1e30: none)
  unsure: f32,   // the nearest a box was left unsure, so far
  best: f32,     // the nearest hit so far (1e30: none)
  near: f32,     // (the eye) where the nearest clear body's bounds begin
  packed: u32,   // flags (bits 0..4) | n (bits 5..9) | base (bits 10..31)
  dtin: f32,     // the key of the last box marched: where the ray came in,
  dinst: u32,    // its instance,
  drec: u32,     // its record
  band: f32,     // shader.wgsl `band_from`, so far
}
const F_MARCHED: u32 = 1u;  // boxes up to the key d are done
const F_LAMP: u32 = 2u;     // a lamp's ray (any crossing stops it)
const F_MARCHED_CAP: u32 = 4u; // the resume key's earliest hit is at the cut
const F_EYE_DONE: u32 = 8u; // (carried) the eye's answer is in gbuf, the lamp's is waited on
const F_WAITS: u32 = 0x80000000u;

struct FLay {
  cap: u32,
  carry_cap: u32,
  box_cap: u32,
  job_at: u32,
  list_at: u32,
  carry_at: u32,
  box_at: u32,
  bin_at: u32, // fbin: a stage-0 march's boxes by group (fbin_scatter), box_cap words after fbox
//LIVE:   live_at: u32, // lit/formula_live.wgsl: 0 where it is not asked
//LIVE:   live_cells: u32, // (noted to ask)
//LIVE:   live_blocks: u32,
}
@group(0) @binding(49) var<uniform> flay: FLay;
// Packed formula scratch: [fjob | flist | fcarry | fbox | fbin] at offsets in `flay`.
@group(0) @binding(50) var<storage, read_write> fmem: array<u32>;
// Packed formula atomics: [fctl (0..16) | the march's groups (16..112) | fres (112..)].
@group(0) @binding(52) var<storage, read_write> fatom: array<atomic<u32>>;
// The dispatches' sizes (x, y, z, and a spare): the walk's, the march's,
// the proving march's, the settling's, (the clear walls' and the paint's,)
// the binning's and each group's march (a buffer of their own: a dispatch
// may not bind the one it reads its size from).
@group(0) @binding(54) var<storage, read_write> fargs: array<u32>;

const F_JOB: u32 = 9u;
const F_FLAGS_MASK: u32 = 31u;
const F_N_SHIFT: u32 = 5u;
const F_N_MASK: u32 = 31u;
const F_BASE_SHIFT: u32 = 10u;
const F_BOX: u32 = 8u;
const F_RES_AT: u32 = 112u;
const F_CAP: u32 = 0x40000000u;
const F_REC: u32 = 0x3fffffffu;
const F_REFUSED: u32 = 1u;
const F_STARTED_IN: u32 = 2u;
const F_CUR: u32 = 0u;
const F_N: u32 = 1u;
const F_PARKED: u32 = 3u;
const F_PROOF: u32 = 4u;
const F_M1: u32 = 5u;
const F_M2: u32 = 6u;
const F_K: u32 = 7u;
const F_ROUND: u32 = 8u;
const F_BLOCKS: u32 = 9u;
const F_USED: u32 = 10u; // bits 0..7: rounds that ran; bit 31: fbox overflowed
// A stage-0 march of several groups' shaders marches each group's boxes
// alone (lit/mod.rs `Marches::bin`): how many each (F_GCNT), where its
// run of fbin begins (F_GOFF), and where its next box goes (F_GCUR).
const F_MAX_GROUPS: u32 = 32u;
const F_GCNT: u32 = 16u;
const F_GOFF: u32 = 48u;
const F_GCUR: u32 = 80u;
const F_KFIRST: u32 = 4u;
const F_KMOST: u32 = 31u;
const F_WALK_ARGS: u32 = 0u;
const F_MARCH_ARGS: u32 = 4u;
const F_PROOF_ARGS: u32 = 8u;
const F_SETTLE_ARGS: u32 = 12u;
const F_BIN_ARGS: u32 = 24u;
const F_GROUP_ARGS: u32 = 28u; // F_MAX_GROUPS of them
// Each group's normals, a thread a waiting slot where its group kept boxes,
// else none (F_MAX_GROUPS of them; only where `fargs` has room: the web
// player's, lit/mod.rs's has none and runs every normal on F_SETTLE_ARGS).
const F_NORM_ARGS: u32 = 156u;
const CARRIED: u32 = 0x80000000u;
const F_INF: u32 = 0x7f800000u;

fn fcap() -> u32 {
  return flay.cap;
}
fn fcarry_cap() -> u32 {
  return flay.carry_cap;
}
fn fboxes() -> u32 {
  return flay.box_cap;
}
fn fjob_base(slot: u32) -> u32 {
  return flay.job_at + slot * F_JOB;
}
fn fjob_pack(flags: u32, n: u32, base: u32) -> u32 {
  return (flags & F_FLAGS_MASK) | ((n & F_N_MASK) << F_N_SHIFT) | (base << F_BASE_SHIFT);
}
fn fjob_flags_of(p: u32) -> u32 {
  return p & F_FLAGS_MASK;
}
fn fjob_n_of(p: u32) -> u32 {
  return (p >> F_N_SHIFT) & F_N_MASK;
}
fn fjob_base_of(p: u32) -> u32 {
  return p >> F_BASE_SHIFT;
}
fn fjob_load(slot: u32) -> FJob {
  let b = fjob_base(slot);
  return FJob(
    bitcast<f32>(fmem[b]),
    bitcast<f32>(fmem[b + 1u]),
    bitcast<f32>(fmem[b + 2u]),
    bitcast<f32>(fmem[b + 3u]),
    fmem[b + 4u],
    bitcast<f32>(fmem[b + 5u]),
    fmem[b + 6u],
    fmem[b + 7u],
    bitcast<f32>(fmem[b + 8u]),
  );
}
fn fjob_flags(slot: u32) -> u32 {
  return fmem[fjob_base(slot) + 4u] & F_FLAGS_MASK;
}
fn fjob_set_flags(slot: u32, v: u32) {
  let idx = fjob_base(slot) + 4u;
  fmem[idx] = (fmem[idx] & ~F_FLAGS_MASK) | (v & F_FLAGS_MASK);
}
fn fjob_set_near(slot: u32, v: f32) {
  fmem[fjob_base(slot) + 3u] = bitcast<u32>(v);
}
// A lamp's `near`: F_QUAD | a moving quad's pixels that want its answer
// (lamp.wgsl `lamp_quad`), or 0.
const F_QUAD: u32 = 0x80000000u;
fn fjob_set_quad(slot: u32, need: u32) {
  fmem[fjob_base(slot) + 3u] = select(0u, F_QUAD | (need & 15u), need != 0u);
}
fn fjob_quad(slot: u32) -> u32 {
  let q = fmem[fjob_base(slot) + 3u];
  return select(0u, q, (q & F_QUAD) != 0u);
}
// The lamp's answer `k` for the pixel `i` of `slot`, and for every pixel of its
// quad that wants it where its ray stood for a moving quad.
fn fsun_put(slot: u32, i: u32, k: u32) {
  gbuf[i].sun = k;
  let quad = fjob_quad(slot);
  if quad == 0u {
    return;
  }
  // (The quads begin on the band's even rows: lamp.wgsl `lamp_quad`.)
  let x0 = (i % cam.width) & ~1u;
  let y = i / cam.width;
  let y0 = round.y0 + ((y - round.y0) & ~1u);
  for (var q = 0u; q < 4u; q++) {
    if (quad & (1u << q)) != 0u {
      gbuf[(y0 + (q >> 1u)) * cam.width + x0 + (q & 1u)].sun = k;
    }
  }
}
fn fjob_set_n(slot: u32, v: u32) {
  let idx = fjob_base(slot) + 4u;
  fmem[idx] = (fmem[idx] & ~(F_N_MASK << F_N_SHIFT)) | ((v & F_N_MASK) << F_N_SHIFT);
}
fn flist_at(i: u32) -> u32 {
  return flay.list_at + i;
}
fn fres_at(r: u32) -> u32 {
  return F_RES_AT + r;
}

// The walk's: the slot, where its boxes go and how many it may keep, how
// many it keeps, the last of them by key, where the first not kept
// begins, and the key of the last box marched.
var<private> fslot: u32;
var<private> f_base: u32;
var<private> f_k: u32 = 1u;
// The round's own k (`F_K`: every walk's alike), which the march strides by; a
// pixel short of room may keep fewer (`park_offer`), never more.
var<private> f_k_round: u32 = 1u;
var<private> f_n: u32 = 0u;
// No room was left for its boxes: none kept, walked again next round.
var<private> f_full: bool = false;
var<private> fm_key: FKey;
var<private> fm_at: u32;
var<private> fq: f32 = 1e30;
var<private> fd_have: bool = false;
var<private> fd_key: FKey;
// The flags the rounds before left.
var<private> f_was: u32 = 0u;

struct FKey {
  earliest: f32,
  tin: f32,
  inst: u32,
  rec: u32, // includes F_CAP for saving and restoring the resume key
}

fn fkey(tin: f32, ii: u32, rec: u32, at_cut: f32) -> FKey {
  return FKey(select(tin, min(tin, at_cut), (rec & F_CAP) != 0u), tin, ii, rec & (F_REC | F_CAP));
}

fn fkey_before(a: FKey, b: FKey) -> bool {
  if a.earliest != b.earliest {
    return a.earliest < b.earliest;
  }
  if a.tin != b.tin {
    return a.tin < b.tin;
  }
  if a.inst != b.inst {
    return a.inst < b.inst;
  }
  return (a.rec & F_REC) < (b.rec & F_REC);
}

// The next single above x (x finite): a box that begins exactly where the
// first not kept begins is still met.
fn f_above(x: f32) -> f32 {
  if x >= 1e30 {
    return x;
  }
  return bitcast<f32>(bitcast<u32>(x) + select(1u, 0xffffffffu, x < 0.0));
}

fn fbox_at(rec: u32) -> u32 {
  return flay.box_at + rec * F_BOX;
}
fn fbox_key(b: u32, at_cut: f32) -> FKey {
  return fkey(bitcast<f32>(fmem[b + 4u]), fmem[b + 5u], fmem[b + 6u], at_cut);
}

//LIVE: // Which cells of a part in windows hold any of it at this moment (lit/formula_live.wgsl), two words each
//LIVE: // of `fmem`: first every cell's 4 x 4 x 4 parts, then as the grid's own tree, each block's of 4 x 4 x 4
//LIVE: // cells, of 16 and of 64. `unit.w`: 2 and the place of the window's first. (Else, or deeper: all held.)
//LIVE: // Layer `k`'s place after the first, for a grid of `n` cells.
//LIVE: fn live_layer(n: vec3u, k: u32) -> u32 {
//LIVE:   var at = 0u;
//LIVE:   for (var j = 0u; j < k; j++) {
//LIVE:     let b = live_grid(n, j);
//LIVE:     at += b.x * b.y * b.z;
//LIVE:   }
//LIVE:   return at;
//LIVE: }
//LIVE: fn live_grid(n: vec3u, k: u32) -> vec3u {
//LIVE:   return (n + (1u << (2u * k)) - 1u) >> vec3u(2u * k);
//LIVE: }
//LIVE: fn live_word(at: u32, n: vec3u, k: u32, q: vec3u) -> u32 {
//LIVE:   let b = live_grid(n, k);
//LIVE:   return flay.live_at + 2u * (at + live_layer(n, k) + q.x + b.x * (q.y + b.y * q.z));
//LIVE: }
//LIVE: const LIVE_LAYERS: u32 = 4u;
//LIVE: // The slots of the tree's block at `c`, level `lvl` (walk_body), that hold any of instance `ii`'s part.
//LIVE: fn f_live(ii: u32, lvl: u32, c: vec3i) -> vec2u {
//LIVE:   let w = insts[ii].unit.w;
//LIVE:   if flay.live_at == 0u || w < 2.0 || lvl + 1u >= LIVE_LAYERS {
//LIVE:     return vec2u(0xffffffffu);
//LIVE:   }
//LIVE:   let at = live_word(u32(w) - 2u, vec3u(insts[ii].n.xyz), lvl + 1u, vec3u(c) >> vec3u(2u * lvl + 2u));
//LIVE:   return vec2u(fmem[at], fmem[at + 1u]);
//LIVE: }
//LIVE: // The parts 0..4 of a cell along each axis from `lo` to `hi`, a bit each: x, then y, then z.
//LIVE: fn f_cells(lo: vec3f, hi: vec3f) -> vec2u {
//LIVE:   let a = vec3u(clamp(vec3i(floor(lo)), vec3i(0), vec3i(3)));
//LIVE:   let b = vec3u(clamp(vec3i(floor(hi)), vec3i(0), vec3i(3)));
//LIVE:   let m = ((vec3u(2u) << b) - 1u) & ~((vec3u(1u) << a) - 1u);
//LIVE:   let y = (m.y & 1u) | ((m.y & 2u) << 3u) | ((m.y & 4u) << 6u) | ((m.y & 8u) << 9u);
//LIVE:   let layer = m.x * y;
//LIVE:   return vec2u(layer * ((m.z & 1u) | ((m.z & 2u) << 15u)), layer * (((m.z >> 2u) & 1u) | ((m.z & 8u) << 13u)));
//LIVE: }
//LIVE: // Whether the ray meets none of instance `ii`'s part in its box of one cell at `bmin`: from `x` into
//LIVE: // the box and `D` on, in cells.
//LIVE: fn f_empty(ii: u32, bmin: vec3i, size: i32, x: vec3f, D: vec3f) -> bool {
//LIVE:   let w = insts[ii].unit.w;
//LIVE:   if flay.live_at == 0u || w < 2.0 || size != 1 {
//LIVE:     return false;
//LIVE:   }
//LIVE:   let at = live_word(u32(w) - 2u, vec3u(insts[ii].n.xyz), 0u, vec3u(bmin));
//LIVE:   let held = vec2u(fmem[at], fmem[at + 1u]);
//LIVE:   // (In eight stretches, each within two parts along each axis, and a little about it.)
//LIVE:   for (var s = 0u; s < 8u; s++) {
//LIVE:     let a = 4.0 * (x + D * (f32(s) * 0.125));
//LIVE:     let b = 4.0 * (x + D * (f32(s + 1u) * 0.125));
//LIVE:     if any((held & f_cells(min(a, b) - 0.01, max(a, b) + 0.01)) != vec2u(0u)) {
//LIVE:       return false;
//LIVE:     }
//LIVE:   }
//LIVE:   return true;
//LIVE: }

// try_box (`//Q:`): a box of a part drawn from its formula, which the ray
// comes into `tin` from where it starts. Kept if among the f_k first by
// key; the first not kept bounds the walk. (A box met twice, its body
// walked again with more work, may be kept twice: it is marched twice,
// and the rest is as it would be.)
fn park_offer(ii: u32, rec: u32, tin: f32, p: vec3f, span: f32, entered: bool, cap: bool) {
  let key = fkey(tin, ii, rec | select(0u, F_CAP, cap), clip_t);
  if fd_have && !fkey_before(fd_key, key) {
    return; // (marched in an earlier round)
  }
  if f_n == 0u && !f_full {
    // (The pixel's room, at its first such box. Where half the room is taken a
    // pixel keeps one box, where a quarter is two: a view inside a part drawn
    // from its formula, every pixel at its boxes, walks more pixels a round,
    // each fewer boxes, rather than leave most for a round that may not come.
    // Where room is plenty, as many as ever. The room's last few, to the last.)
    let room = fboxes();
    let used = atomicLoad(&fatom[F_BLOCKS]);
    if f_k > 1u && used >= (room >> 1u) {
      f_k = 1u;
    } else if f_k > 2u && used >= (room >> 2u) {
      f_k = 2u;
    } else if f_k > 4u && used >= (room >> 3u) {
      f_k = 4u;
    }
    f_base = atomicAdd(&fatom[F_BLOCKS], f_k);
    if f_base < room && f_base + f_k > room {
      f_k = room - f_base;
      f_full = false;
    } else {
      f_full = f_base + f_k > room;
    }
  }
  if f_full || (f_n >= f_k && !fkey_before(key, fm_key)) {
    fq = min(fq, key.earliest);
    best = min(best, f_above(fq));
    return;
  }
  var at = f_n;
  let replaced = f_n >= f_k;
  if replaced {
    at = fm_at;
    fq = min(fq, fm_key.earliest);
    best = min(best, f_above(fq));
  } else {
    f_n++;
  }
  let b = fbox_at(f_base + at);
  fmem[b] = bitcast<u32>(p.x);
  fmem[b + 1u] = bitcast<u32>(p.y);
  fmem[b + 2u] = bitcast<u32>(p.z);
  fmem[b + 3u] = bitcast<u32>(span);
  fmem[b + 4u] = bitcast<u32>(tin);
  fmem[b + 5u] = ii;
  fmem[b + 6u] = key.rec | (u32(entered) << 31u);
  fmem[b + 7u] = fslot;
  // The last kept, by key.
  if replaced {
    fm_key = key;
    fm_at = at;
    for (var k = 0u; k < f_n; k++) {
      let kept = fbox_key(fbox_at(f_base + k), clip_t);
      if fkey_before(fm_key, kept) {
        fm_key = kept;
        fm_at = k;
      }
    }
  } else if f_n == 1u || fkey_before(fm_key, key) {
    fm_key = key;
    fm_at = at;
  }
}

// Binned as the walk parks them (the web player, 2 to 8 groups' shaders):
// at the end of fmem, past each group's run of box_cap words of fbin, a
// byte a formula (its group, 0xff none) and then two words, how many
// formulas the bytes tell (0: not binned here; `fbin_*` or one shader) and
// where the bytes begin. lit/mod.rs's fmem ends at fbin: never binned here.
fn f_direct_bin() -> bool {
  let n = arrayLength(&fmem);
  return n > flay.bin_at + flay.box_cap + 2u && fmem[n - 2u] > 0u;
}
fn f_group_lut(fid: u32) -> u32 {
  let n = arrayLength(&fmem);
  if fid >= fmem[n - 2u] {
    return 0xffffffffu;
  }
  return (fmem[fmem[n - 1u] + (fid >> 2u)] >> ((fid & 3u) * 8u)) & 0xffu;
}

// A walk begins: nothing kept; in a later round, the key of the last box
// marched and what the rounds before knew (`again`). `later`: a later
// round's walk.
fn park_begin(again: bool, later: bool) {
  f_n = 0u;
  f_full = false;
  // (A moving picture's first walk keeps twice as many where the room is
  // large: its rounds are few. A resting one's, F_KFIRST, as ever.)
  let k_first = select(F_KFIRST, 2u * F_KFIRST, (round.spare.x & ROUND_FAST_CROSS) != 0u && fboxes() >= 262144u);
  f_k = select(k_first, max(atomicLoad(&fatom[F_K]), 1u), later);
  f_k_round = f_k;
  fq = 1e30;
  fd_have = false;
  f_was = 0u;
  if again {
    let j = fjob_load(fslot);
    let fl = fjob_flags_of(j.packed);
    fd_have = (fl & F_MARCHED) != 0u;
    fd_key = fkey(j.dtin, j.dinst, j.drec | select(0u, F_CAP, (fl & F_MARCHED_CAP) != 0u), clip_t);
    unsure_from = j.unsure;
    band_from = j.band;
    f_was = fl;
  }
}

// The walk done, boxes to march: the pixel waits on the march's list (or,
// where none could be kept, on the next walk's).
fn park(best_so_far: f32, flags: u32) {
  let jb = fjob_base(fslot);
  let fl = flags | (f_was & (F_MARCHED | F_MARCHED_CAP));
  fmem[jb] = bitcast<u32>(fq);
  fmem[jb + 1u] = bitcast<u32>(unsure_from);
  fmem[jb + 8u] = bitcast<u32>(band_from);
  fmem[jb + 2u] = bitcast<u32>(best_so_far);
  if f_n == 0u {
    fmem[jb + 4u] = fjob_pack(fl, 0u, 0u);
    let next = 1u - (atomicLoad(&fatom[F_CUR]) & 1u);
    fmem[flist_at(next * fcap() + atomicAdd(&fatom[F_N + next], 1u))] = fslot;
    return;
  }
  fmem[jb + 4u] = fjob_pack(fl, f_n, f_base);
  atomicStore(&fatom[F_K], f_k_round);
  let direct = f_direct_bin();
  for (var k = 0u; k < f_n; k++) {
    let bk = f_base + k;
    let r = fres_at(4u * bk);
    atomicStore(&fatom[r], F_INF);
    atomicStore(&fatom[r + 1u], F_INF);
    atomicStore(&fatom[r + 2u], 0u);
    atomicStore(&fatom[r + 3u], F_INF);
    if direct {
      // (Its group's run of fbin, for that group's march alone: `fplan_direct`.)
      let g = f_group_lut(geo_word((fmem[fbox_at(bk) + 6u] & F_REC) + 1u) & 0x7fffffffu);
      if g < F_MAX_GROUPS {
        let dst = atomicAdd(&fatom[F_GCNT + g], 1u);
        if dst < flay.box_cap {
          fmem[flay.bin_at + g * flay.box_cap + dst] = bk;
        }
      }
    }
  }
  let k = atomicAdd(&fatom[F_PARKED], 1u);
  fmem[flist_at(2u * fcap() + k)] = fslot;
}

// What a later round of the picture carries: the pixel's place on `left`
// (k) and the half of fcarry its round writes.
fn carry_out(k: u32, i: u32) -> u32 {
  let half = 1u - (round.spare.x & 1u);
  if k >= fcarry_cap() / 2u {
    return i;
  }
  let at = flay.carry_at + 8u * (half * (fcarry_cap() / 2u) + k);
  let j = fjob_load(fslot);
  fmem[at] = bitcast<u32>(j.dtin);
  fmem[at + 1u] = j.dinst;
  fmem[at + 2u] = j.drec;
  fmem[at + 3u] = fjob_flags_of(j.packed);
  fmem[at + 4u] = bitcast<u32>(j.unsure);
  fmem[at + 5u] = 0u;
  fmem[at + 6u] = bitcast<u32>(j.near);
  fmem[at + 7u] = bitcast<u32>(j.band);
  return i | CARRIED;
}
// A pixel the round before left with what it carries, read into its slot:
// true where it carries anything.
fn carry_in(k: u32) -> bool {
  let half = round.spare.x & 1u;
  if !BOUNDED || round.listed == 0u || (todo[round.y0 + k] & CARRIED) == 0u {
    return false;
  }
  let at = flay.carry_at + 8u * (half * (fcarry_cap() / 2u) + round.y0 + k);
  let jb = fjob_base(fslot);
  fmem[jb + 5u] = fmem[at];
  fmem[jb + 6u] = fmem[at + 1u];
  fmem[jb + 7u] = fmem[at + 2u];
  fmem[jb + 4u] = fmem[at + 3u] & F_FLAGS_MASK;
  fmem[jb + 1u] = fmem[at + 4u];
  fmem[jb + 3u] = fmem[at + 6u];
  fmem[jb + 8u] = fmem[at + 7u];
  return true;
}

// A pixel left after the submission's last round of the formula's march:
// on `left` for a later round of the picture, with what it carries.
fn leave_for_later(i: u32) {
  atomicAdd(&left[13], 1u);
  let k = atomicAdd(&left[0], 1u);
  atomicStore(&left[LEFT_AT + k], carry_out(k, i));
}

// The slot of the pixel thread `gid` draws in a pass over the submission's
// set (`pixel_of`'s order).
fn slot_of(gid: vec3u) -> u32 {
  if round.listed == 0u {
    return gid.y * cam.width + gid.x;
  }
  return (gid.x >> 3u) * 64u + gid.y * 8u + (gid.x & 7u);
}
// The pixel of a slot.
fn pixel_at(slot: u32) -> u32 {
  if round.listed == 0u {
    return round.y0 * cam.width + slot;
  }
  return todo[round.y0 + slot] & 0x7fffffffu;
}
// The k-th slot on the walk list a later round takes, or none.
fn walk_slot(k: u32) -> u32 {
  let cur = atomicLoad(&fatom[F_CUR]) & 1u;
  if k >= atomicLoad(&fatom[F_N + cur]) {
    return 0xffffffffu;
  }
  return fmem[flist_at(cur * fcap() + k)];
}

// Between the passes of a round, one thread: the sizes of the next
// dispatch, for `n` threads (64 a group; wide lists in rows of groups).
fn f_args(at: u32, n: u32, cap: u32) {
  var g = (n + 63u) / 64u;
  if cap > 0u && fargs[cap + 3u] > 0u {
    g = min(g, fargs[cap + 3u]);
  }
  let x = min(g, 32768u);
  fargs[at] = x;
  fargs[at + 1u] = select((g + x - 1u) / max(x, 1u), 0u, g == 0u);
  fargs[at + 2u] = 1u;
}
// The threads the march passes aim to keep busy: a box's stretch is cut
// in as many pieces as leave a list this long, at most F_MOST.
const F_THREADS: u32 = 262144u;
const F_MOST: u32 = 32u;
// (The proving march's: its pieces are fewer and each takes longer.)
const F_THREADS2: u32 = 262144u;
const F_MOST2: u32 = 256u;

fn f_left() -> u32 {
  return 2u * fcap() + min(fcap(), fboxes());
}
fn f_room() -> u32 {
  let avail = flay.carry_at - flay.list_at;
  let used = f_left();
  if avail <= used {
    return 0u;
  }
  return (avail - used) >> 1u;
}

// The samples' grid is the walk's, spare slots and all, binned or not: else
// it would move as compiled shaders replace bytecode.
// `fargs[F_WALK_ARGS + 3u]` caps pieces per box when non-zero (e.g. 1 in
// native passes so adaptive banding and retry batches never shift ray samples).
fn f_slots(parked: u32) -> u32 {
  return parked * max(atomicLoad(&fatom[F_K]), 1u);
}
fn f_plan_pieces(parked: u32) -> u32 {
  let cap = fargs[F_WALK_ARGS + 3u];
  let most = select(F_MOST, min(F_MOST, cap), cap > 0u);
  let m = clamp(F_THREADS / max(f_slots(parked), 1u), 1u, most);
  atomicStore(&fatom[F_M1], m);
  f_args(F_SETTLE_ARGS, parked, F_SETTLE_ARGS);
  return m;
}
@compute @workgroup_size(1)
fn fplan_march() {
  let parked = atomicLoad(&fatom[F_PARKED]);
  let m = f_plan_pieces(parked);
  f_args(F_MARCH_ARGS, f_slots(parked) * m, F_MARCH_ARGS);
}
// Before binning a march of several groups' shaders: no box in any group
// yet, and a thread a box the round's walk kept.
@compute @workgroup_size(1)
fn fplan_bin() {
  for (var g = 0u; g < F_MAX_GROUPS; g++) {
    atomicStore(&fatom[F_GCNT + g], 0u);
  }
  f_args(F_BIN_ARGS, f_slots(atomicLoad(&fatom[F_PARKED])), 0u);
}
// Between counting and placing them: each group's run of fbin, how many
// pieces a box (one for every group: the proving march cuts again by it),
// and each group's march, a thread a piece of its boxes alone.
fn f_plan_g() {
  let parked = atomicLoad(&fatom[F_PARKED]);
  let m = f_plan_pieces(parked);
  for (var g = 0u; g < F_MAX_GROUPS; g++) {
    let c = atomicLoad(&fatom[F_GCNT + g]);
    f_args(F_GROUP_ARGS + 4u * g, c * m, F_MARCH_ARGS);
    if F_NORM_ARGS + 4u * g + 2u < arrayLength(&fargs) {
      f_args(F_NORM_ARGS + 4u * g, select(0u, parked, c > 0u), F_SETTLE_ARGS);
    }
  }
}
@compute @workgroup_size(1)
fn fplan_groups() {
  var off = 0u;
  for (var g = 0u; g < F_MAX_GROUPS; g++) {
    let c = atomicLoad(&fatom[F_GCNT + g]);
    atomicStore(&fatom[F_GOFF + g], off);
    atomicStore(&fatom[F_GCUR + g], off);
    off += c;
  }
  f_plan_g();
}
@compute @workgroup_size(1)
fn fplan_direct() {
  for (var g = 0u; g < F_MAX_GROUPS; g++) {
    atomicStore(&fatom[F_GOFF + g], g * flay.box_cap);
  }
  f_plan_g();
}
//J: // A box the round's walk kept, as a thread of the binning's (`fbin_count`'s
//J: // order: the k-th box of every waiting slot, then the next k), and the
//J: // group whose shader marches its formula (`formula_group`, made with the
//J: // groups' shaders): none past the slot's boxes or of no group's formula.
//J: fn fbin_box(t: u32) -> vec2u {
//J:   let parked = atomicLoad(&fatom[F_PARKED]);
//J:   let fk = max(atomicLoad(&fatom[F_K]), 1u);
//J:   if t >= parked * fk {
//J:     return vec2u(0u, 0xffffffffu);
//J:   }
//J:   let slot = fmem[flist_at(2u * fcap() + t % parked)];
//J:   let packed = fmem[fjob_base(slot) + 4u];
//J:   let kk = t / parked;
//J:   if kk >= fjob_n_of(packed) {
//J:     return vec2u(0u, 0xffffffffu);
//J:   }
//J:   let k = fjob_base_of(packed) + kk;
//J:   let rec = fmem[fbox_at(k) + 6u];
//J:   return vec2u(k, formula_group(geo_word((rec & F_REC) + 1u) & 0x7fffffffu));
//J: }
//J: @compute @workgroup_size(64)
//J: fn fbin_count(@builtin(global_invocation_id) gid: vec3u, @builtin(num_workgroups) nw: vec3u) {
//J:   _ = lay.prg_len;
//J:   let b = fbin_box(gid.x + 64u * nw.x * gid.y);
//J:   if b.y < F_MAX_GROUPS {
//J:     atomicAdd(&fatom[F_GCNT + b.y], 1u);
//J:   }
//J: }
//J: @compute @workgroup_size(64)
//J: fn fbin_scatter(@builtin(global_invocation_id) gid: vec3u, @builtin(num_workgroups) nw: vec3u) {
//J:   _ = lay.prg_len;
//J:   let b = fbin_box(gid.x + 64u * nw.x * gid.y);
//J:   if b.y < F_MAX_GROUPS {
//J:     fmem[flay.bin_at + atomicAdd(&fatom[F_GCUR + b.y], 1u)] = b.x;
//J:   }
//J: }
// Before the proving march: the pieces the quick one left, each cut again.
@compute @workgroup_size(1)
fn fplan_proof() {
  let n = min(atomicLoad(&fatom[F_PROOF]), f_room());
  let m = clamp(F_THREADS2 / max(n, 1u), 1u, F_MOST2);
  atomicStore(&fatom[F_M2], m);
  f_args(F_PROOF_ARGS, n * m, F_MARCH_ARGS);
}
// Before settling: the slots that waited. (`fplan_march`, `fplan_groups`
// and `fplan_direct` size it too: nothing dispatches this now.)
@compute @workgroup_size(1)
fn fplan_settle() {
  f_args(F_SETTLE_ARGS, atomicLoad(&fatom[F_PARKED]), F_SETTLE_ARGS);
}
// Before the next walk: the list the march put pixels back on is the one
// walked; the one walked before, and the march's, emptied.
@compute @workgroup_size(1)
fn fplan_walk() {
  let cur = atomicLoad(&fatom[F_CUR]) & 1u;
  let next = 1u - cur;
  let cur_n = atomicLoad(&fatom[F_N + cur]);
  let parked = atomicLoad(&fatom[F_PARKED]);
  let blocks = atomicLoad(&fatom[F_BLOCKS]);
  let r_now = atomicLoad(&fatom[F_ROUND]);
  let n = atomicLoad(&fatom[F_N + next]);
  var used = atomicLoad(&fatom[F_USED]);
  if parked > 0u || cur_n > 0u {
    used = (used & 0x80000000u) | max(used & 255u, r_now + 1u);
  }
  if n > 0u {
    used = (used & 0x80000000u) | max(used & 255u, r_now + 2u);
  }
  if blocks > fboxes() {
    used |= 0x80000000u;
  }
  atomicStore(&fatom[F_USED], used);
  atomicStore(&fatom[F_CUR], next);
  atomicStore(&fatom[F_N + cur], 0u);
  atomicStore(&fatom[F_PARKED], 0u);
  atomicStore(&fatom[F_PROOF], 0u);
  atomicStore(&fatom[F_BLOCKS], 0u);
  // (The next walk bins its boxes afresh: `park`.)
  for (var g = 0u; g < F_MAX_GROUPS; g++) {
    atomicStore(&fatom[F_GCNT + g], 0u);
  }
  // (Boxes a pixel: twice the round before's, as many as their room holds
  // for every one walked. At rest the round before's is at most
  // F_KFIRST << (r - 1); a moving picture's first may be more.)
  let r = min(atomicAdd(&fatom[F_ROUND], 1u) + 1u, 8u);
  let twice = max(F_KFIRST << r, 2u * atomicLoad(&fatom[F_K]));
  atomicStore(&fatom[F_K], clamp(fboxes() / max(n, 1u), 1u, min(F_KMOST, twice)));
  f_args(F_WALK_ARGS, n, 0u);
}
// The part a pixel left for good was in (web/src/layout.ts `waitsOn`).
fn waits_on(i: u32, slot: u32) {
  if !BOUNDED && (fjob_flags(slot) & F_MARCHED) != 0u {
    gbuf[i].look = F_WAITS | fmem[fjob_base(slot) + 6u];
  }
}
// After a submission's last round of the eye's (or the lamp's) walk: the
// pixels still waiting are left for a later round of the picture, with
// what they carry to it.
@compute @workgroup_size(64)
fn fleave_eye(@builtin(global_invocation_id) gid: vec3u, @builtin(num_workgroups) nw: vec3u) {
  let slot = walk_slot(gid.x + 64u * nw.x * gid.y);
  if slot == 0xffffffffu {
    return;
  }
  fslot = slot;
  let i = pixel_at(slot);
  gbuf[i].flags |= UNFINISHED;
  waits_on(i, slot);
  leave_for_later(i);
}
@compute @workgroup_size(64)
fn fleave_lamp(@builtin(global_invocation_id) gid: vec3u, @builtin(num_workgroups) nw: vec3u) {
  let slot = walk_slot(gid.x + 64u * nw.x * gid.y);
  if slot == 0xffffffffu {
    return;
  }
  fslot = slot;
  // (A moving quad's: left lit, as `lamp_quad` left it.)
  if fjob_quad(slot) != 0u {
    return;
  }
  let i = pixel_at(slot);
  if (round.spare.x & 0x40000000u) != 0u {
    gbuf[i].sun = 1u;
    atomicAdd(&left[13], 1u);
    return;
  }
  gbuf[i].flags |= UNFINISHED;
  waits_on(i, slot);
  fjob_set_flags(slot, fjob_flags(slot) | F_EYE_DONE);
  leave_for_later(i);
}
