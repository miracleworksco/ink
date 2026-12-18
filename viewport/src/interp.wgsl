// Formulas run by one interpreter (interp.rs, its layout there): the same
// text for every model, its formulas words of `prg`. Each step is the
// arithmetic compiled.rs writes for it (its plain value `NAME`, its slope
// `NAME_slope`), so the picture is the compiled code's. Registers are the
// thread's own (F_REGS), in its group's memory; a program that needs more
// and may not spill (a paint, or a formula of more slots than its head can
// say; interp.rs `WIDE`) has its head say so, and is run with every register in
// the thread's own memory (F_WIDE, slower: `fx_run`, the same loop made of
// `fw_run` by interp.rs `wgsl`). Only a model with such a program is drawn
// with the text that has that loop (F_WIDE over 1): the loop in a pass
// slows every formula's (the robot arm's picture by 40%), run or not.
// A formula needing more than the group's registers spills values to
// slots of the thread's own memory (`fs`, F_SPILL of them; `fds` for a
// slope's), stored where made and loaded again where read (interp.rs
// `allot`): its instructions are in the `//V:` lines, which only the text
// of a model with such a program has (interp.rs `wgsl`), so no other
// model's pays for them. A pass that reaches `fs` zeroes it for every
// thread it starts, so paints, run once a pixel, are run by `fp_run`, a
// loop without them (paint.rs splits a paint until it fits). A text that
// runs paints alone (interp.rs `Text::paint`) has as many registers as its
// paints name (F_REGS). Every register a program names is under its file's
// size (interp.rs `program` refuses one that needs more), masked to it
// anyway. (A register past the last is the last: interp.rs never names one.)
fn f_reg(r: u32) -> u32 {
  return min(r, F_REGS - 1u);
}
const F_SWAP: u32 = 32u;
const F_BCONST: u32 = 64u;
const F_BMOMENT: u32 = 128u;
const F_MOMENT: u32 = 29u;
const F_PIECE: u32 = 26u;
const F_JOIN: u32 = 27u;
const F_NOP: u32 = 28u;
const F_NONE: u32 = 255u;
// (interp.rs `NO_STORE`: a value no instruction reads.)
const F_NO_STORE: u32 = 248u;
// (A program's head's second word: its registers are the wide file's.)
const F_WIDE_BIT: u32 = 65536u;
// (A paint's head's second word, its first 0: no instructions, its six
// channels' values the words after it, a channel given where its bit of the
// low six is: interp.rs `CONST_PAINT`.)
const F_CONST_PAINT: u32 = 32768u;
// (interp.rs SPILL and RELOAD.)
const F_SPILL_OP: u32 = 30u;
const F_RELOAD: u32 = 31u;
//VP: var<private> fs: array<f32, F_SPILL>;
//VP: fn f_spilled(s: u32) -> f32 { return fs[min(s, F_SPILL - 1u)]; }
//VP: fn f_spill(s: u32, v: f32) { fs[min(s, F_SPILL - 1u)] = v; }
//VP: var<private> fds: array<vec4f, F_SPILLD>;
//VP: fn fd_spilled(s: u32) -> vec4f { return fds[min(s, F_SPILLD - 1u)]; }
//VP: fn fd_spill(s: u32, v: vec4f) { fds[min(s, F_SPILLD - 1u)] = v; }
//VS: @group(0) @binding(51) var<storage, read_write> fspill: array<u32>;
//VS: fn f_spilled(s: u32) -> f32 { return bitcast<f32>(fspill[f_spill_tid * F_SPILL + min(s, F_SPILL - 1u)]); }
//VS: fn f_spill(s: u32, v: f32) { fspill[f_spill_tid * F_SPILL + min(s, F_SPILL - 1u)] = bitcast<u32>(v); }
//VS: fn fd_spilled(s: u32) -> vec4f { let i = (f_spill_tid * F_SPILLD + min(s, F_SPILLD - 1u)) * 4u; return vec4f(bitcast<f32>(fspill[i]), bitcast<f32>(fspill[i + 1u]), bitcast<f32>(fspill[i + 2u]), bitcast<f32>(fspill[i + 3u])); }
//VS: fn fd_spill(s: u32, v: vec4f) { let i = (f_spill_tid * F_SPILLD + min(s, F_SPILLD - 1u)) * 4u; fspill[i] = bitcast<u32>(v.x); fspill[i + 1u] = bitcast<u32>(v.y); fspill[i + 2u] = bitcast<u32>(v.z); fspill[i + 3u] = bitcast<u32>(v.w); }

// The table's place: the programs' last word.
fn f_head() -> u32 {
  return geo_word(lay.prg_len - 1u);
}
// The table's first word is 0 at run time, which no compiler can know.
fn fence_word() -> u32 {
  return geo_word(f_head());
}
fn grids_at() -> u32 {
  return geo_word(f_head() + 1u);
}
// Formula k's program (a formula of no model's: none).
fn f_program(k: u32) -> u32 {
  let h = f_head();
  return select(0xffffffffu, geo_word(h + 4u + 3u * k), k < geo_word(h + 2u));
}
fn changing_mine(k: u32) -> bool {
  return true;
}
// Its part's whole formula, and the steps that runs with every piece.
fn changing_whole(k: u32) -> vec2u {
  let h = f_head();
  if k >= geo_word(h + 2u) {
    return vec2u(k, 0u);
  }
  return vec2u(geo_word(h + 5u + 3u * k), geo_word(h + 6u + 3u * k));
}

// (The registers in the group's memory, a column a thread: `f_lane`, the
// thread's place in its group of F_LANES (64, or 32 for scalar passes), set by
// common.wgsl `begin_group`.)
var<workgroup> fw: array<f32, F_REGS * F_LANES>;
fn fw_get(r: u32) -> f32 {
  return fw[f_reg(r) * F_LANES + (f_lane & (F_LANES - 1u))];
}
fn fw_set(r: u32, v: f32) {
  fw[f_reg(r) * F_LANES + (f_lane & (F_LANES - 1u))] = v;
}
// (The wide file: the thread's own.)
var<private> fx: array<f32, F_WIDE>;
fn fx_get(r: u32) -> f32 {
  return fx[min(r, F_WIDE - 1u)];
}
fn fx_set(r: u32, v: f32) {
  fx[min(r, F_WIDE - 1u)] = v;
}
fn f_get(r: u32, wide: bool) -> f32 {
  if F_WIDE > 1u && wide {
    return fx_get(r);
  }
  return fw_get(r);
}

// Four instructions of a program from word w.
fn f_block(w: u32) -> array<vec2u, 4> {
  return array<vec2u, 4>(vec2u(geo_word(w), geo_word(w + 1u)), vec2u(geo_word(w + 2u), geo_word(w + 3u)), vec2u(geo_word(w + 4u), geo_word(w + 5u)), vec2u(geo_word(w + 6u), geo_word(w + 7u)));
}

// Whether a piece's guard (F_PIECE: word 0 `w0`, word 1 `w1`) runs it in
// a box of pieces `pieces`: a mask's bits (w1 the pieces it guards), or,
// with F_SWAP, a piece by number (an indexed formula's, interp.rs) looked
// for in the box's set at word `pieces` (every piece: 0xffffffff); with
// F_BCONST too, 32 pieces by their word w1 of the set (none where it is 0).
fn f_piece(pieces: u32, w0: u32, w1: u32) -> bool {
  if (w0 & F_SWAP) == 0u {
    return (pieces & w1) != 0u;
  }
  if pieces == 0xffffffffu {
    return true;
  }
  if (w0 & F_BCONST) != 0u {
    return geo_word(pieces + w1) != 0u;
  }
  return ((geo_word(pieces + (w1 >> 5u)) >> (w1 & 31u)) & 1u) != 0u;
}

// RUN: (from here to END, the loop on the group's registers; interp.rs
// `wgsl` makes `fx_` of every `fw_` in it for the wide file.)
// The second operand: a constant, a moment's number (read from its word
// where it is read: interp.rs), or a register.
fn fw_b(w0: u32, w1: u32) -> f32 {
  if (w0 & F_BCONST) != 0u {
    return bitcast<f32>(w1);
  }
  if (w0 & F_BMOMENT) != 0u {
    return bitcast<f32>(geo_word(w1));
  }
  return fw_get(w0 >> 24u);
}

// x, y and z in registers 0, 1 and 2 from a program's start (interp.rs
// `PINNED`); its instructions after the head.
fn fw_begin(at: u32, p: vec3f) -> u32 {
  fw_set(0u, p.x);
  fw_set(1u, p.y);
  fw_set(2u, p.z);
  return at + 4u;
}

// The program at `at` at p, the pieces `pieces` run: its value (its
// registers left in `fw`, a paint's channels among them). Four
// instructions are fetched at once, and the next four while they run (a
// program has eight NOPs after its last): a thread waits on what it reads
// (instructions, a grid's samples, a moment's number: read where an
// instruction reads it, from words every thread shares); the kind of step
// is found in a few tests, not one a kind (each thread of a group runs its
// own formula).
fn fw_run(at: u32, p: vec3f, pieces: u32) -> f32 {
  let n = geo_word(at);
  let out = geo_word(at + 1u);
  let joins = (out >> 8u) & 255u;
  // (The union's start: the largest single, not an infinity.)
  var r = bitcast<f32>(select(0xff7fffffu, 0x7f7fffffu, joins == 19u));
  let base = fw_begin(at, p);
  var i = 0u;
  var c = f_block(base);
  while i < n {
    let nx = f_block(base + 2u * i + 8u);
    // (Where the next four begin: four on, or where a piece skipped ends.)
    var to = i + 4u;
    for (var k = 0u; k < 4u; k++) {
      let w0 = c[k].x;
      let w1 = c[k].y;
      let op = w0 & 31u;
      let a0 = fw_get((w0 >> 16u) & 255u);
      var a = a0;
      var v = 0.0;
      if op < 15u {
        if op < 9u {
          if op == 0u {
            v = bitcast<f32>(w1);
          } else if op < 4u {
            v = select(select(p.z, p.y, op == 2u), p.x, op == 1u);
          } else {
            // neg, abs, sqrt, square
            let s = select(sqrt(max(a, 0.0)), a * a, op == 8u);
            v = select(select(s, abs(a), op == 6u), -a, op == 5u);
          }
        } else {
          switch op {
            case 9u: { v = exp(a); }
            case 10u: { v = select(0.0, log(a), a > 0.0); }
            case 11u: { v = sin(a); }
            case 12u: { v = cos(a); }
            case 13u: { v = select(0.0, tan(a), cos(a) != 0.0); }
            default: { v = floor(a); }
          }
        }
      } else if op < 21u {
        // add, sub, mul, div, min, max
        let b0 = fw_b(w0, w1);
        let sw = (w0 & F_SWAP) != 0u;
        a = select(a0, b0, sw);
        let b = select(b0, a0, sw);
        let s = select(a + b, a - b, op == 16u);
        let m = select(min(a, b), max(a, b), op == 20u);
        let d = select(0.0, a / b, b != 0.0);
        v = select(select(select(m, d, op == 18u), a * b, op == 17u), s, op < 17u);
      } else if op < 24u {
        let b0 = fw_b(w0, w1);
        let sw = (w0 & F_SWAP) != 0u;
        a = select(a0, b0, sw);
        let b = select(b0, a0, sw);
        switch op {
          case 21u: { v = atan2(a, b); }
          case 22u: { v = c_power(a, b); }
          default: { v = emax(a, b); }
        }
      } else if op == 24u {
        v = fw_get(select(w1 & 255u, w0 >> 24u, a < 0.0));
      } else if op == 25u {
        v = grid_value(w1 >> 11u, (w1 >> 8u) & 7u, vec3f(a, fw_get(w0 >> 24u), fw_get(w1 & 255u)));
      } else if op == F_MOMENT {
        v = bitcast<f32>(geo_word(w1));
//V:      } else if op == F_RELOAD {
//V:        v = f_spilled(w1);
      } else {
        // A piece's guard (its pieces not run: skipped), a piece joined, a
        // NOP, a spill: no register written.
//V:        if op == F_SPILL_OP {
//V:          f_spill(w1, a);
//V:        }
        if op == F_PIECE && !f_piece(pieces, w0, w1) {
          to = i + k + 1u + (w0 >> 8u);
          break;
        }
        if op == F_JOIN {
          r = select(max(r, a), min(r, a), joins == 19u);
        }
        continue;
      }
      let o = (w0 >> 8u) & 255u;
      if o < F_NO_STORE {
        fw_set(o, v);
      }
    }
    if to == i + 4u {
      c = nx;
    } else {
      c = f_block(base + 2u * to);
    }
    i = to;
  }
  if joins != 0u {
    return r;
  }
  return fw_get(out & 255u);
}
// END

// The program at `at` at p (`fw_run`), in the file its head says.
fn f_run(at: u32, p: vec3f, pieces: u32) -> f32 {
  if F_WIDE > 1u && (geo_word(at + 1u) & F_WIDE_BIT) != 0u {
    return fx_run(at, p, pieces);
  }
  return fw_run(at, p, pieces);
}

// (Formula k's place kept the same way.)
var<private> fi_k: u32 = 0xffffffffu;
var<private> fi_kat: u32 = 0xffffffffu;
fn changing_value(k: u32, p: vec3f, pieces: u32) -> f32 {
  if k != fi_k {
    fi_k = k;
    fi_kat = f_program(k);
  }
  if fi_kat == 0xffffffffu {
    return 1.0;
  }
  return f_run(fi_kat, p, pieces);
}

// The value and its gradient (compiled.rs `NAME_slope`): a register's
// value in x, its gradient per millimetre in yzw. Narrow programs reuse
// `fw` in workgroup memory (16 threads * 63 vec4f = 16,128 bytes, zero
// private scratch VRAM); only wide programs (`F_SLOPE_PRIV > 1`) use
// private memory.
var<private> fd_wide: array<vec4f, F_SLOPE_PRIV>;
fn fd_get(r: u32) -> vec4f {
  if F_SLOPE_PRIV > 1u || F_LANES < 64u {
    return fd_wide[min(r, F_SLOPE_PRIV - 1u)];
  }
  let i = f_reg(r) * 64u + (f_lane & 15u);
  return vec4f(fw[i], fw[i + 16u], fw[i + 32u], fw[i + 48u]);
}
fn fd_set(r: u32, v: vec4f) {
  if F_SLOPE_PRIV > 1u || F_LANES < 64u {
    fd_wide[min(r, F_SLOPE_PRIV - 1u)] = v;
    return;
  }
  let i = f_reg(r) * 64u + (f_lane & 15u);
  fw[i] = v.x;
  fw[i + 16u] = v.y;
  fw[i + 32u] = v.z;
  fw[i + 48u] = v.w;
}
fn f_bd(w0: u32, w1: u32) -> vec4f {
  if (w0 & F_BCONST) != 0u {
    return vec4f(bitcast<f32>(w1), 0.0, 0.0, 0.0);
  }
  if (w0 & F_BMOMENT) != 0u {
    return vec4f(bitcast<f32>(geo_word(w1)), 0.0, 0.0, 0.0);
  }
  return fd_get(w0 >> 24u);
}
fn changing_slope(k: u32, p: vec3f, pieces: u32) -> vec4f {
  let at = f_program(k);
  if at == 0xffffffffu {
    return vec4f(1.0, 0.0, 0.0, 0.0);
  }
  let n = geo_word(at);
  let out = geo_word(at + 1u);
  let joins = (out >> 8u) & 255u;
  var r = bitcast<f32>(select(0xff7fffffu, 0x7f7fffffu, joins == 19u));
  var g = vec3f(0.0);
  let base = at + 4u;
  var i = 0u;
  fd_set(0u, vec4f(p.x, 1.0, 0.0, 0.0));
  fd_set(1u, vec4f(p.y, 0.0, 1.0, 0.0));
  fd_set(2u, vec4f(p.z, 0.0, 0.0, 1.0));
  while i < n {
    let w0 = geo_word(base + 2u * i);
    let w1 = geo_word(base + 2u * i + 1u);
    i++;
    let op = w0 & 31u;
    if op == F_PIECE {
      if !f_piece(pieces, w0, w1) {
        i += w0 >> 8u;
      }
      continue;
    }
    let A0 = fd_get((w0 >> 16u) & 255u);
    let a = A0.x;
    let da = A0.yzw;
    if op == F_JOIN {
      if select(a > r, a < r, joins == 19u) {
        r = a;
        g = da;
      }
      continue;
    }
    var v = 0.0;
    var d = vec3f(0.0);
    switch op {
      case 0u: { v = bitcast<f32>(w1); }
      case 1u: { v = p.x; d = vec3f(1.0, 0.0, 0.0); }
      case 2u: { v = p.y; d = vec3f(0.0, 1.0, 0.0); }
      case 3u: { v = p.z; d = vec3f(0.0, 0.0, 1.0); }
      case 5u: { v = -a; d = -da; }
      case 6u: { v = abs(a); d = select(da, -da, a < 0.0); }
      case 7u: {
        v = sqrt(max(a, 0.0));
        d = select(vec3f(0.0), da * (0.5 / v), a > 0.0);
      }
      case 8u: { v = a * a; d = 2.0 * a * da; }
      case 9u: { v = exp(a); d = v * da; }
      case 10u: {
        v = select(0.0, log(a), a > 0.0);
        d = select(vec3f(0.0), da / a, a > 0.0);
      }
      case 11u: { v = sin(a); d = cos(a) * da; }
      case 12u: { v = cos(a); d = -sin(a) * da; }
      case 13u: {
        v = select(0.0, tan(a), cos(a) != 0.0);
        d = select(vec3f(0.0), da / (cos(a) * cos(a)), cos(a) != 0.0);
      }
      case 14u: { v = floor(a); }
      case 29u: { v = bitcast<f32>(geo_word(w1)); }
//V:      case 30u: { fd_spill(w1, A0); }
//V:      case 31u: { let s = fd_spilled(w1); v = s.x; d = s.yzw; }
      case 15u, 16u, 17u, 18u, 19u, 20u, 21u, 22u, 23u: {
        let B0 = f_bd(w0, w1);
        let sw = (w0 & F_SWAP) != 0u;
        let A = select(A0, B0, sw);
        let B = select(B0, A0, sw);
        let a = A.x;
        let da = A.yzw;
        let b = B.x;
        let db = B.yzw;
        switch op {
          case 15u: { v = a + b; d = da + db; }
          case 16u: { v = a - b; d = da - db; }
          case 17u: { v = a * b; d = a * db + b * da; }
          case 18u: {
            v = select(0.0, a / b, b != 0.0);
            d = select(vec3f(0.0), (da - v * db) / b, b != 0.0);
          }
          case 19u: { v = min(a, b); d = select(db, da, a < b); }
          case 20u: { v = max(a, b); d = select(db, da, a > b); }
          case 21u: { v = atan2(a, b); d = atan2_slope(a, b, da, db); }
          case 22u: {
            v = c_power(a, b);
            d = select(vec3f(0.0), v * (b / a * da + log(max(a, 1e-30)) * db), a > 0.0);
          }
          default: { v = emax(a, b); d = emax_slope(a, b, da, db, v); }
        }
      }
      case 24u: {
        let chosen = fd_get(select(w1 & 255u, w0 >> 24u, a < 0.0));
        v = chosen.x;
        d = chosen.yzw;
      }
      case 25u: {
        let B = fd_get(w0 >> 24u);
        let C = fd_get(w1 & 255u);
        let id = w1 >> 11u;
        let m = (w1 >> 8u) & 7u;
        let q = vec3f(a, B.x, C.x);
        v = grid_value(id, m, q);
        // (The interpolant's slope by the chain rule through its
        // coordinates: each axis's derivative the component with that
        // axis more, 0 along one it already has or a coordinate that does
        // not change.)
        let dq = array<vec3f, 3>(da, B.yzw, C.yzw);
        for (var ax = 0u; ax < 3u; ax++) {
          if ((m >> ax) & 1u) == 0u && any(dq[ax] != vec3f(0.0)) {
            d += grid_value(id, m | (1u << ax), q) * dq[ax];
          }
        }
      }
      default: {}
    }
    let o = (w0 >> 8u) & 255u;
    if o < F_NO_STORE {
      fd_set(o, vec4f(v, d));
    }
  }
  if joins != 0u {
    return vec4f(r, g);
  }
  return fd_get(out & 255u);
}

// A paint's program at `at` at p, on `fp_get`/`fp_set` (a thread's own array
// `fp_r` in `shade_paint`, the group's `fw` elsewhere: interp.rs `wgsl`).
// Keeps `fw_run`'s four-wide prefetch and branchless arithmetic (to the bit)
// without pieces, joins or spills; its grids go through `fp_grid`, which a
// text whose paints read none makes 0.
fn fp_b(w0: u32, w1: u32) -> f32 {
  if (w0 & F_BCONST) != 0u {
    return bitcast<f32>(w1);
  }
  if (w0 & F_BMOMENT) != 0u {
    return bitcast<f32>(geo_word(w1));
  }
  return fp_get(w0 >> 24u);
}
fn fp_begin(at: u32, p: vec3f) -> u32 {
  fp_set(0u, p.x);
  fp_set(1u, p.y);
  fp_set(2u, p.z);
  return at + 4u;
}
fn fp_read(r: u32, wide: bool) -> f32 {
  if F_WIDE > 1u && wide {
    return fx_get(r);
  }
  return fp_get(r);
}
fn fp_run(at: u32, p: vec3f) {
  let n = geo_word(at);
  let base = fp_begin(at, p);
  var i = 0u;
  var c = f_block(base);
  while i < n {
    let nx = f_block(base + 2u * i + 8u);
    for (var k = 0u; k < 4u; k++) {
      let w0 = c[k].x;
      let w1 = c[k].y;
      let op = w0 & 31u;
      let a0 = fp_get((w0 >> 16u) & 255u);
      var a = a0;
      var v = 0.0;
      if op < 15u {
        if op < 9u {
          if op == 0u {
            v = bitcast<f32>(w1);
          } else if op < 4u {
            v = select(select(p.z, p.y, op == 2u), p.x, op == 1u);
          } else {
            // neg, abs, sqrt, square
            let s = select(sqrt(max(a, 0.0)), a * a, op == 8u);
            v = select(select(s, abs(a), op == 6u), -a, op == 5u);
          }
        } else {
          switch op {
            case 9u: { v = exp(a); }
            case 10u: { v = select(0.0, log(a), a > 0.0); }
            case 11u: { v = sin(a); }
            case 12u: { v = cos(a); }
            case 13u: { v = select(0.0, tan(a), cos(a) != 0.0); }
            default: { v = floor(a); }
          }
        }
      } else if op < 21u {
        // add, sub, mul, div, min, max
        let b0 = fp_b(w0, w1);
        let sw = (w0 & F_SWAP) != 0u;
        a = select(a0, b0, sw);
        let b = select(b0, a0, sw);
        let s = select(a + b, a - b, op == 16u);
        let m = select(min(a, b), max(a, b), op == 20u);
        let d = select(0.0, a / b, b != 0.0);
        v = select(select(select(m, d, op == 18u), a * b, op == 17u), s, op < 17u);
      } else if op < 24u {
        let b0 = fp_b(w0, w1);
        let sw = (w0 & F_SWAP) != 0u;
        a = select(a0, b0, sw);
        let b = select(b0, a0, sw);
        switch op {
          case 21u: { v = atan2(a, b); }
          case 22u: { v = c_power(a, b); }
          default: { v = emax(a, b); }
        }
      } else if op == 24u {
        v = fp_get(select(w1 & 255u, w0 >> 24u, a < 0.0));
      } else if op == 25u {
        v = fp_grid(w1 >> 11u, (w1 >> 8u) & 7u, vec3f(a, fp_get(w0 >> 24u), fp_get(w1 & 255u)));
      } else if op == F_MOMENT {
        v = bitcast<f32>(geo_word(w1));
      } else {
        continue;
      }
      let o = (w0 >> 8u) & 255u;
      if o < F_NO_STORE {
        fp_set(o, v);
      }
    }
    c = nx;
    i += 4u;
  }
}

// Part k's paint's program where p is: its cells' tree (interp.rs `table`,
// paint.rs), two words a node, a leaf's first word 3 (none: 0xffffffff).
// (Kept for the next ask where a pixel asks its cost, then its paint: a
// bounded pass's. Another asks once.)
var<private> fp_key: vec4u = vec4u(0xffffffffu);
var<private> fp_at: u32 = 0xffffffffu;
fn f_paint_at(k: u32, p: vec3f) -> u32 {
  if !BOUNDED {
    return f_paint_find(k, p);
  }
  let key = vec4u(k, bitcast<vec3u>(p));
  if all(key == fp_key) {
    return fp_at;
  }
  fp_key = key;
  fp_at = f_paint_find(k, p);
  return fp_at;
}
fn f_paint_find(k: u32, p: vec3f) -> u32 {
  let h = f_head();
  if k >= geo_word(h + 3u) {
    return 0xffffffffu;
  }
  let t = geo_word(h + 4u + 3u * geo_word(h + 2u) + 2u * k);
  if t == 0xffffffffu {
    return t;
  }
  var n = t;
  for (var d = 0u; d < 64u; d++) {
    let w0 = geo_word(n);
    if (w0 & 3u) == 3u {
      break;
    }
    n = t + 2u * ((w0 >> 2u) + select(1u, 0u, p[w0 & 3u] < bitcast<f32>(geo_word(n + 1u))));
  }
  return geo_word(n + 1u);
}
// Part k's paint at p (compiled.rs `wgsl_paint`): its six channels, -1e30
// where the body's own number holds. A leaf of constants (`F_CONST_PAINT`)
// is its words, read without running anything.
fn changing_paint(k: u32, p: vec3f) -> array<f32, 6> {
  var c = array<f32, 6>(-1e30, -1e30, -1e30, -1e30, -1e30, -1e30);
  let at = f_paint_at(k, p);
  if at == 0xffffffffu {
    return c;
  }
  let head = geo_word(at + 1u);
  if geo_word(at) == 0u && (head & F_CONST_PAINT) != 0u {
    for (var j = 0u; j < 6u; j++) {
      if ((head >> j) & 1u) != 0u {
        c[j] = bitcast<f32>(geo_word(at + 2u + j));
      }
    }
    return c;
  }
  let wide = (head & F_WIDE_BIT) != 0u;
  if F_WIDE > 1u && wide {
    fx_run(at, p, 0xffffffffu);
  } else {
    fp_run(at, p);
  }
  let ch = vec2u(geo_word(at + 2u), geo_word(at + 3u));
  for (var j = 0u; j < 6u; j++) {
    let r = (ch[j / 4u] >> (8u * (j % 4u))) & 255u;
    if r != F_NONE {
      c[j] = fp_read(r, wide);
    }
  }
  return c;
}
// Its steps there, what running it costs (shade.wgsl pays for them): as
// many steps of shader code as `changing_cost` says.
fn changing_paint_steps(k: u32, p: vec3f) -> u32 {
  let at = f_paint_at(k, p);
  if at == 0xffffffffu {
    return 0u;
  }
  return min(geo_word(at), 0xfffffffu / F_COST) * F_COST;
}
// What an instruction costs, in steps of shader code (TURNS
// `changing_cost`, interp.rs `COST`): a native group's formula (one
// `changing_mine` leaves to them, interp.rs `wgsl_mine`) its own step.
fn changing_step_cost(k: u32) -> u32 {
  return select(1u, F_COST, changing_mine(k));
}
