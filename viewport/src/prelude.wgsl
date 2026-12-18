// What every formula made shader code needs once (compiled.rs PRELUDE).
//
// The value of a formula (`NAME`, `NAME_slope`) is plain single precision:
// what the sampling march, the hit's normal and paint use. What the proving
// marches rely on (`NAME_range`: every value a formula takes over a box;
// `NAME_drange`: that and its slope's range along a way; `NAME_err`, a
// point's value and bound, is the range over the point's own small box) is
// interval arithmetic: every number is a pair (lo, hi) the real value is
// between, and every operation on them is one of the PRIMITIVES below,
// whose ends are moved out, once, in `iv_round`, by what the GPU's
// arithmetic may take from them under WGSL's rules (section "Floating
// Point Accuracy"):
// - + - * are correctly rounded, but either way: under one unit (2^-23 of
//   the value). / is 2.5 units for a divisor in [2^-126, 2^126]; sqrt as
//   1 / inverseSqrt, taken as 8; exp and exp2 3 + 2|x| units; log and log2
//   3 units, or 2^-21 within [0.5, 2].
// - Subnormal numbers may be flushed to zero, in an operand or a result:
//   every end is moved out by IV_TINY beside its units, more than a flush
//   of a result takes; an end that is itself subnormal is first moved out
//   to IV_TINY (`iv_norm`), so a flush of an operand only ever moves an end
//   outward.
// - A compiler may reassociate (WGSL 15.7.5): each primitive's result is
//   passed through `fz` (an exclusive or with a word that is 0 at run time
//   but that no compiler can know is: `fence_word`), so each operation
//   runs on the operands written.
// - It may assume no overflow, infinity or NaN, and once an intermediate
//   overflows or is infinite or NaN the value is indeterminate (WGSL 15.7):
//   nothing can be caught after the fact, so the rule is a precondition,
//   kept BEFORE each operation. Every number the bound arithmetic runs on
//   is finite: an end is within IV_BIG or is the mark IV_INF = 1e19
//   (unbounded that way, perhaps infinite), so sums stay under 2e19 and
//   products under 1e38, a single's; every argument of a division, sqrt,
//   exp and log is checked or clamped into its domain before the call.
//   What comes in is finite by construction: a constant and a moment's
//   number by the CPU (compiled.rs `interval_of`, `moment_word`: an
//   infinite kernel value comes in as a finite mark of its sign), a grid's
//   samples (grids.rs `Grid::unsound`: no bound reads a grid with one not
//   finite), the slope bound (shapes.rs `lip_of`, by its bits), the held ray (the
//   walk's singles). `iv_norm`'s comparisons
//   normalise finite ends; they are not a NaN detector.
// - An interval holds the KERNEL's value (ink-core graph.rs `un_f64`,
//   `bin_f64`: an extended real; NaN never, for a provable formula,
//   compiled.rs `Changing::unprovable`): an unbounded end holds the
//   infinity that way too, and each operation's special points (ln 0 =
//   -infinity, x / 0 = 0, pow(0, -n) = +infinity, atan2 of either zero on
//   the negative axis = +pi, ...) are the kernel's
//   (tests/kernel_semantics.rs `special_points_are_the_kernels`, its
//   table in the README).
// The COMPOSITES (sin, cos, tan, atan2, powers, emax, a grid's reading,
// slope ranges, the marches' proofs) are written only as calls of the
// primitives, a polynomial's remainder stated as one interval added; none
// does float arithmetic of its own (tests/mechanism.rs
// `bound_code_does_no_arithmetic_but_the_primitives_own` checks the
// shader text).

// The fence (above): every `_range`, `_drange` and march sets it first
// (`iv_begin`).
var<private> fz0: u32 = 0u;
fn fz(x: f32) -> f32 {
  return bitcast<f32>(bitcast<u32>(x) ^ fz0);
}
fn fz2(x: vec2f) -> vec2f {
  return bitcast<vec2f>(bitcast<vec2u>(x) ^ vec2u(fz0));
}
fn fz3(x: vec3f) -> vec3f {
  return bitcast<vec3f>(bitcast<vec3u>(x) ^ vec3u(fz0));
}
fn iv_begin() {
  fz0 = fence_word();
}

// A unit in the last place, relative (2^-23).
const IV_U: f32 = 1.1920929e-7;
// More than any flush to zero takes (2^-126 = 1.2e-38), many times over.
const IV_TINY: f32 = 1e-36;
// Ends past this are unbounded; an unbounded end is IV_INF (its sums with
// any end stay past IV_BIG, its products finite: 1e38).
const IV_BIG: f32 = 1e18;
const IV_INF: f32 = 1e19;
const IV_NEG_INF: f32 = -1e19;
// Arguments the GPU's functions are trusted on: sqrt's and log's above
// IV_LEAST (2^-100: well normal), exp's and exp2's within these.
const IV_LEAST: f32 = 7.888609e-31;
const IV_SQRT_LEAST: f32 = 8.881784e-16;

// ==== PRIMITIVES ====
// Each takes and gives normalised intervals (`iv_norm`); tests/mechanism.rs
// `primitives_hold_every_value_on_this_gpu` holds each against double.

// An interval as every primitive leaves it: an end past IV_BIG, infinite
// or NaN unbounded that way (a lower end past +IV_BIG lowered to IV_BIG,
// an upper end past -IV_BIG raised to it: both still bounds); a subnormal
// end moved out to IV_TINY (a GPU may flush it to 0, which could move it
// in).
fn iv_norm(o: vec2f) -> vec2f {
  // (The subnormal ends found from their bits, before any operation that
  // might flush them.)
  let b = bitcast<vec2u>(o);
  let sub = ((b & vec2u(0x7f800000u)) == vec2u(0u)) & ((b & vec2u(0x007fffffu)) != vec2u(0u));
  let lo = select(min(o.x, IV_BIG), IV_NEG_INF, !(o.x >= -IV_BIG));
  let hi = select(max(o.y, -IV_BIG), IV_INF, !(o.y <= IV_BIG));
  return vec2f(select(lo, -IV_TINY, sub.x), select(hi, IV_TINY, sub.y));
}
// The one place rounding is accounted: `r`'s ends, each worked out by one
// operation of the GPU on its operands, each within `n` units in the last
// place of its real value s (and `ab` more, absolute) beside a flush.
// Moved out by that many units of the end c as computed (a unit of s is at
// most one of c where n <= 1: c is s rounded; else at most two), plus ab
// and IV_TINY (a flush: what only a tiny c can have lost), then one single
// further out (`iv_next_out`: what rounding that subtraction itself may
// have taken), normalised. The unit of c is its exponent's power of two
// times 2^-23, read from its bits: d is exact but for the IV_TINY and ab
// added.
fn iv_round(r: vec2f, n: vec2f, ab: f32) -> vec2f {
  let c = fz2(r);
  let p2 = bitcast<vec2f>(bitcast<vec2u>(c) & vec2u(0x7f800000u));
  let m = select(2.0 * n, n, n <= vec2f(1.0));
  let d = p2 * (m * IV_U) + vec2f(ab + IV_TINY);
  let o = fz2(vec2f(c.x - d.x, c.y + d.y));
  return iv_norm(iv_next_out(o));
}
// The single below o.x and the one above o.y (a 0 end: IV_TINY out).
fn iv_next_out(o: vec2f) -> vec2f {
  let b = bitcast<vec2u>(o);
  let lo = select(select(-IV_TINY, bitcast<f32>(b.x + 1u), o.x < 0.0), bitcast<f32>(b.x - 1u), o.x > 0.0);
  let hi = select(select(IV_TINY, bitcast<f32>(b.y + 1u), o.y > 0.0), bitcast<f32>(b.y - 1u), o.y < 0.0);
  return vec2f(lo, hi);
}
fn iv_all() -> vec2f {
  return vec2f(IV_NEG_INF, IV_INF);
}
fn iv_known(a: vec2f) -> bool {
  return a.x >= -IV_BIG && a.y <= IV_BIG;
}
fn iv_zero(a: vec2f) -> bool {
  return a.x == 0.0 && a.y == 0.0;
}
// A single that is the value exactly (a sample, a box's end, a whole number).
fn iv_exact(x: f32) -> vec2f {
  return iv_norm(vec2f(x));
}
// A box's own ends, as given (each coordinate's least and most).
fn iv_coord(lo: f32, hi: f32) -> vec2f {
  return iv_norm(vec2f(lo, hi));
}
// A single within `n` units of the value (a moment's number, rounded from
// double: half a unit, and a flush).
fn iv_single(x: f32, n: f32) -> vec2f {
  if !(abs(x) <= IV_BIG) {
    return iv_all();
  }
  return iv_round(vec2f(x), vec2f(n), 0.0);
}
fn iv_neg(a: vec2f) -> vec2f {
  return vec2f(-a.y, -a.x);
}
fn iv_abs(a: vec2f) -> vec2f {
  return vec2f(max(max(a.x, -a.y), 0.0), max(-a.x, a.y));
}
fn iv_min(a: vec2f, b: vec2f) -> vec2f {
  return min(a, b);
}
fn iv_max(a: vec2f, b: vec2f) -> vec2f {
  return max(a, b);
}
// Either of a and b.
fn iv_hull(a: vec2f, b: vec2f) -> vec2f {
  return vec2f(min(a.x, b.x), max(a.y, b.y));
}
// a, where the value is known to be within k too (sin within [-1, 1]).
fn iv_meet(a: vec2f, k: vec2f) -> vec2f {
  let r = vec2f(max(a.x, k.x), min(a.y, k.y));
  return select(r, k, r.x > r.y);
}
fn iv_floor(a: vec2f) -> vec2f {
  return floor(a);
}
// The kernel's select: b where a < 0, else c.
fn iv_select(a: vec2f, b: vec2f, c: vec2f) -> vec2f {
  return select(select(iv_hull(b, c), c, a.x >= 0.0), b, a.y < 0.0);
}
fn iv_fix(r: vec2f, lo_inf: bool, hi_inf: bool) -> vec2f {
  return vec2f(select(r.x, IV_NEG_INF, lo_inf), select(r.y, IV_INF, hi_inf));
}
// (An exact 0 added or multiplied by changes nothing or makes 0 exactly:
// no widening, so a chain of them stays exact.)
// (An unbounded end plus any end is past IV_BIG: unbounded.)
fn iv_add(a: vec2f, b: vec2f) -> vec2f {
  let r = iv_round(a + b, vec2f(1.0), 0.0);
  return select(select(r, a, iv_zero(b)), b, iv_zero(a));
}
fn iv_sub(a: vec2f, b: vec2f) -> vec2f {
  return iv_add(a, iv_neg(b));
}
fn iv_mul(a: vec2f, b: vec2f) -> vec2f {
  let p = vec4f(a.x * b.x, a.x * b.y, a.y * b.x, a.y * b.y);
  let r = iv_round(vec2f(min(min(p.x, p.y), min(p.z, p.w)), max(max(p.x, p.y), max(p.z, p.w))), vec2f(1.0), 0.0);
  return select(select(iv_all(), r, iv_known(a) && iv_known(b)), vec2f(0.0), iv_zero(a) || iv_zero(b));
}
// The kernel's a / b (graph.rs `div_f64`): 0 where b is 0, either zero. A
// divisor exactly 0: 0; a dividend exactly 0: 0 (0 / x, and the kernel's
// 0 / 0); one whose
// range holds 0, or comes within 2^-100 of it, or a quotient past IV_BIG:
// unbounded.
fn iv_div(a: vec2f, b: vec2f) -> vec2f {
  if iv_zero(a) || iv_zero(b) {
    return vec2f(0.0);
  }
  if !iv_known(a) || !iv_known(b) || !(b.x > 0.0 || b.y < 0.0) {
    return iv_all();
  }
  let least = select(-b.y, b.x, b.x > 0.0);
  let most = max(abs(a.x), abs(a.y));
  if !(least >= IV_LEAST) || !(most <= IV_BIG * least) {
    return iv_all();
  }
  let p = vec4f(a.x / b.x, a.x / b.y, a.y / b.x, a.y / b.y);
  return iv_round(vec2f(min(min(p.x, p.y), min(p.z, p.w)), max(max(p.x, p.y), max(p.z, p.w))), vec2f(2.5), 0.0);
}
fn iv_sq(a: vec2f) -> vec2f {
  let m = iv_abs(a);
  let r = iv_round(m * m, vec2f(1.0), 0.0);
  return vec2f(max(r.x, 0.0), r.y);
}
// sqrt(max(a, 0)), the kernel's (+infinity's root unbounded, -infinity's
// 0): an end under IV_LEAST taken as 0 (below)
// or IV_LEAST (above), whose roots are exact bounds.
fn iv_sqrt(a: vec2f) -> vec2f {
  if a.y <= 0.0 {
    return vec2f(0.0);
  }
  let l = select(sqrt(clamp(a.x, IV_LEAST, IV_BIG)), 0.0, a.x <= IV_LEAST);
  let h = select(sqrt(clamp(a.y, IV_LEAST, IV_BIG)), IV_SQRT_LEAST, a.y <= IV_LEAST);
  let r = iv_round(vec2f(l, h), vec2f(8.0), 0.0);
  return iv_fix(vec2f(max(r.x, 0.0), r.y), false, a.y > IV_BIG);
}
// exp: rising; an argument below -87 gives at least 0, above 41 unbounded.
fn iv_exp(a: vec2f) -> vec2f {
  let x = clamp(a, vec2f(-87.0), vec2f(41.0));
  let r = iv_round(exp(x), vec2f(3.0) + 2.0 * abs(x), 0.0);
  return iv_fix(vec2f(select(max(r.x, 0.0), 0.0, a.x < -87.0), r.y), false, a.y > 41.0);
}
fn iv_exp2(a: vec2f) -> vec2f {
  let x = clamp(a, vec2f(-125.0), vec2f(59.0));
  let r = iv_round(exp2(x), vec2f(3.0) + 2.0 * abs(x), 0.0);
  return iv_fix(vec2f(select(max(r.x, 0.0), 0.0, a.x < -125.0), r.y), false, a.y > 59.0);
}
// The kernel's ln (graph.rs `ln_f64`): ln a where a > 0, -infinity where
// a is 0 (either zero), 0 where a < 0. A wholly negative a: exactly 0.
// Else an argument that may be under IV_LEAST (0 among it) leaves the low
// end unbounded; the high end is ln of max(a.y, IV_LEAST) (rising), and 0
// where a may be negative. (It was 0 at a = 0, the old viewer's own rule:
// round eight, finding 2.)
fn iv_log(a: vec2f) -> vec2f {
  if a.y < 0.0 {
    return vec2f(0.0);
  }
  let x = clamp(a, vec2f(IV_LEAST), vec2f(IV_BIG));
  let r = iv_round(log(x), vec2f(3.0), 4.8e-7);
  let lo = select(r.x, IV_NEG_INF, a.x < IV_LEAST);
  let hi = select(r.y, max(r.y, 0.0), a.x < 0.0);
  return iv_fix(vec2f(lo, hi), false, a.y > IV_BIG);
}
// log2 where a > 0 (pow's; the caller has a above IV_LEAST).
fn iv_log2(a: vec2f) -> vec2f {
  if !(a.x >= IV_LEAST) {
    return iv_all();
  }
  let x = clamp(a, vec2f(IV_LEAST), vec2f(IV_BIG));
  let r = iv_round(log2(x), vec2f(3.0), 4.8e-7);
  return iv_fix(r, false, a.y > IV_BIG);
}

// A point's value and bound from the range over its box (`NAME_err`): a
// value near its middle and how far either end is from it, rounded up
// (unknown: IV_BIG).
fn iv_midrad(r: vec2f) -> vec2f {
  if !iv_known(r) {
    return vec2f(0.0, IV_BIG);
  }
  let m = fz(0.5 * r.x + 0.5 * r.y);
  let s = fz2(vec2f(r.y - m, m - r.x));
  let t = fz2(s + abs(s) * (3.0 * IV_U) + vec2f(IV_TINY));
  return vec2f(m, max(max(t.x, t.y), 0.0));
}
// The box p - pe .. p + pe (pe >= 0), each end rounded out: per axis.
fn iv_box(p: vec3f, pe: vec3f) -> array<vec2f, 3> {
  let lo = fz3(p - pe);
  let hi = fz3(p + pe);
  let l = fz3(lo - fz3(abs(lo) * (3.0 * IV_U) + vec3f(IV_TINY)));
  let h = fz3(hi + fz3(abs(hi) * (3.0 * IV_U) + vec3f(IV_TINY)));
  return array<vec2f, 3>(iv_norm(vec2f(l.x, h.x)), iv_norm(vec2f(l.y, h.y)), iv_norm(vec2f(l.z, h.z)));
}

// ==== COMPOSITES ====
// Only calls of the primitives, comparisons of ends (which way to go) and
// constant intervals (a remainder stated as one).

// Plain values (no bound), for the sampling march, normals and paint:
// not bound code.
fn c_power(a: f32, b: f32) -> f32 {
  var v = 0.0;
  if a > 0.0 {
    v = pow(a, b);
  } else if a == 0.0 {
    v = select(0.0, 1.0, b == 0.0);
  } else if floor(b) == b {
    v = pow(-a, b) * select(1.0, -1.0, fract(abs(b) * 0.5) == 0.5);
  }
  return select(0.0, v, abs(v) < 3.0e38);
}
fn emax(a: f32, b: f32) -> f32 {
  let m = max(a, b);
  let pa = max(a, 0.0);
  let pb = max(b, 0.0);
  return select(m, sqrt(pa * pa + pb * pb), m > 0.0);
}
// (atan2's slope, a function so that no constant operand's square is left
// for the compiler to fold past a single: round eight, finding 4.)
fn atan2_slope(a: f32, b: f32, da: vec3f, db: vec3f) -> vec3f {
  let r = a * a + b * b;
  return select(vec3f(0.0), (b * da - a * db) / r, r > 0.0);
}
fn emax_slope(a: f32, b: f32, da: vec3f, db: vec3f, v: f32) -> vec3f {
  let m = max(a, b);
  let pa = max(a, 0.0);
  let pb = max(b, 0.0);
  return select(select(db, da, a > b), (pa * da + pb * db) / max(v, 1e-30), m > 0.0);
}

// A moment's number: the kernel's value rounded from double to a single by
// the CPU (half a unit); one past IV_BIG, infinite among them, comes as the
// largest single of its sign (compiled.rs `moment_word`, finite): at least
// IV_BIG that way, perhaps infinite.
fn iv_moment(m: f32) -> vec2f {
  if m > IV_BIG {
    return vec2f(IV_BIG, IV_INF);
  }
  if m < -IV_BIG {
    return vec2f(IV_NEG_INF, -IV_BIG);
  }
  return iv_single(m, 0.5);
}

// sin and cos over a (the sin's range, then the cos's): at a single m near
// a's middle (`iv_sincos_at`), then about it: sin x = sin m + cos m D -
// sin(xi) D^2 / 2 and cos x = cos m - sin m D - cos(xi) D^2 / 2 for D = x -
// m, the last term stated as [-1/2, 1/2] D^2 (a box's range stays as narrow
// as its slope makes it; Horner's rule on a wide interval is not). Within
// [-1, 1]. |a| past 1e5: [-1, 1].
fn iv_sincos(a: vec2f) -> vec4f {
  let unit = vec4f(-1.0, 1.0, -1.0, 1.0);
  if !(a.x >= -1e5) || !(a.y <= 1e5) {
    return unit;
  }
  let m = iv_midrad(a).x;
  let sc = iv_sincos_at(m);
  let d = iv_sub(a, iv_exact(m));
  let rest = iv_mul(vec2f(-0.5, 0.5), iv_sq(d));
  let s = iv_add(iv_add(sc.xy, iv_mul(sc.zw, d)), rest);
  let c = iv_add(iv_sub(sc.zw, iv_mul(sc.xy, d)), rest);
  return vec4f(iv_meet(s, unit.xy), iv_meet(c, unit.zw));
}
// sin and cos of a single x (taken exactly), as intervals. x = k pi/2 + r
// for a whole k (any k is right): r = x - k C1 - k C2 - k C3 (k C1, k C2
// exact for |k| < 2^16), less k times pi/2's rest (C1 + C2 + C3 is pi/2 to
// 5.2e-14: the interval S_REST). Then sin r and cos r by their Taylor
// polynomials to r^13 and r^14 for |r| <= 1.6, coefficients as intervals
// holding 1/n!, remainders under 1.6^15/15! = 8.9e-10 and 1.6^16/16! =
// 8.9e-11 (S_TAIL, C_TAIL); the quadrant k mod 4 then says which is which,
// and the sign.
const S_C1: f32 = 1.5703125;
const S_C2: f32 = 4.8255920410156250e-4;
const S_C3: f32 = 1.2675908e-6;
const S_REST: vec2f = vec2f(-6e-14, 6e-14);
const S_TAIL: vec2f = vec2f(-9e-10, 9e-10);
const C_TAIL: vec2f = vec2f(-9e-11, 9e-11);
const S_TWO_PI: vec2f = vec2f(0.6366197466850281, 0.6366198062896729);
// (The coefficients of sin r / r and cos r in r^2, highest first: intervals
// holding 1/n! with its sign; sin's has one 0 first, to run with cos's.)
var<private> S_SIN: array<vec2f, 8> = array<vec2f, 8>(
  vec2f(0.0),
  vec2f(1.6059042984295502e-10, 1.6059044372074283e-10),
  vec2f(-2.5052109720036242e-08, -2.5052107943679403e-08),
  vec2f(2.7557318844628753e-06, 2.7557321118365508e-06),
  vec2f(-0.00019841270113829523, -0.00019841268658638),
  vec2f(0.00833333283662796, 0.008333333767950535),
  vec2f(-0.1666666716337204, -0.1666666567325592),
  vec2f(1.0),
);
var<private> S_COS: array<vec2f, 8> = array<vec2f, 8>(
  vec2f(-1.1470746227870698e-11, -1.147074536050896e-11),
  vec2f(2.0876755879584152e-09, 2.08767581000302e-09),
  vec2f(-2.755731998149713e-07, -2.7557317139326187e-07),
  vec2f(2.48015858232975e-05, 2.4801587642286904e-05),
  vec2f(-0.0013888889225199819, -0.00138888880610466),
  vec2f(0.0416666641831398, 0.0416666679084301),
  vec2f(-0.5),
  vec2f(1.0),
);
fn iv_sincos_at(x: f32) -> vec4f {
  let unit = vec4f(-1.0, 1.0, -1.0, 1.0);
  let a = iv_exact(x);
  // (k: x times 2/pi, plus a half, its floor: a choice, not a bound.)
  let kk = iv_floor(iv_add(iv_mul(a, S_TWO_PI), vec2f(0.5)));
  let k = iv_exact(kk.x);
  var r = iv_sub(a, iv_mul(k, vec2f(S_C1)));
  r = iv_sub(r, iv_mul(k, vec2f(S_C2)));
  r = iv_sub(r, iv_mul(k, vec2f(S_C3)));
  r = iv_sub(r, iv_mul(iv_abs(k), S_REST));
  if !(r.x >= -1.6) || !(r.y <= 1.6) {
    return unit;
  }
  // (Horner's rule for both, highest power first, as a loop the compiler
  // cannot unroll: its count is the fence's 0 plus 8.)
  let q = iv_sq(r);
  var ps = vec2f(0.0);
  var pc = vec2f(0.0);
  for (var j = 0u; j < 8u + fz0; j++) {
    ps = iv_add(iv_mul(ps, q), S_SIN[j]);
    pc = iv_add(iv_mul(pc, q), S_COS[j]);
  }
  let s = iv_add(iv_mul(ps, r), S_TAIL);
  let c = iv_add(pc, C_TAIL);
  // (The quadrant: k mod 4, from k's whole value.)
  let quad = i32(kk.x) & 3;
  var sc = vec4f(s, c);
  if quad == 1 {
    sc = vec4f(c, iv_neg(s));
  } else if quad == 2 {
    sc = vec4f(iv_neg(s), iv_neg(c));
  } else if quad == 3 {
    sc = vec4f(iv_neg(c), s);
  }
  return vec4f(iv_meet(sc.xy, unit.xy), iv_meet(sc.zw, unit.zw));
}
// tan: sin over cos (a cos that may be 0, near a pole: unbounded).
fn iv_tan(a: vec2f) -> vec2f {
  let sc = iv_sincos(a);
  return iv_div(sc.xy, sc.zw);
}
// atan of a single z (taken exactly): its size m; past 1, pi/2 - atan(1/m)
// (1/m an interval); then past tan(pi/8) = 0.41421356, pi/4 +
// atan((w - 1) / (w + 1)); atan v for |v| <= 0.4143 by its series to v^17,
// coefficients as intervals holding 1/n, remainder under 0.4143^19/19 =
// 2.9e-9 (A_TAIL); its sign z's. Each case chosen by a select of
// intervals, so the series is worked out once.
const A_TAIL: vec2f = vec2f(-3e-9, 3e-9);
const A_PI4: vec2f = vec2f(0.7853981256484985, 0.7853981852531433);
const A_PI2: vec2f = vec2f(1.570796251296997, 1.5707963705062866);
const A_PI: vec2f = vec2f(3.141592502593994, 3.1415927410125732);
var<private> A_SER: array<vec2f, 9> = array<vec2f, 9>(
  vec2f(0.05882352590560913, 0.05882352963089943),
  vec2f(-0.06666667014360428, -0.06666666269302368),
  vec2f(0.07692307233810425, 0.07692307978868484),
  vec2f(-0.09090909361839294, -0.09090908616781235),
  vec2f(0.1111111044883728, 0.1111111119389534),
  vec2f(-0.1428571492433548, -0.1428571343421936),
  vec2f(0.19999998807907104, 0.20000000298023224),
  vec2f(-0.3333333432674408, -0.3333333134651184),
  vec2f(1.0),
);
fn iv_atan_at(z: f32) -> vec2f {
  if !(z <= IV_BIG) {
    return A_PI2;
  }
  if !(z >= -IV_BIG) {
    return iv_neg(A_PI2);
  }
  let m = iv_abs(iv_exact(z));
  let big = m.x > 1.0;
  let w = select(m, iv_div(vec2f(1.0), m), big);
  let red = w.x > 0.41421356;
  let v = select(w, iv_div(iv_sub(w, vec2f(1.0)), iv_add(w, vec2f(1.0))), red);
  if !(v.x >= -0.4143) || !(v.y <= 0.4143) {
    return iv_hull(iv_neg(A_PI2), A_PI2);
  }
  let q = iv_sq(v);
  var p = vec2f(0.0);
  for (var j = 0u; j < 9u + fz0; j++) {
    p = iv_add(iv_mul(p, q), A_SER[j]);
  }
  var t = iv_add(iv_mul(p, v), A_TAIL);
  t = select(t, iv_add(A_PI4, t), red);
  t = select(t, iv_sub(A_PI2, t), big);
  return select(t, iv_neg(t), z < 0.0);
}
// atan over an interval z: rising, so its low end's low end and its high
// end's high end (one end at a time, in a loop the compiler keeps).
fn iv_atan(z: vec2f) -> vec2f {
  var r = vec2f(IV_INF, IV_NEG_INF);
  for (var e = 0u; e < 2u + fz0; e++) {
    let end = select(z.xx, z.yy, e == 1u);
    r = iv_hull(r, iv_atan_at(end.x));
  }
  return r;
}
// The kernel's atan2(a, b) over a box: where b > 0 throughout, atan(a/b);
// where a > 0 throughout, pi/2 - atan(b/a); where a < 0 throughout,
// -pi/2 - atan(b/a); else (the box may hold the origin, or the cut along
// negative b where the value jumps by 2 pi) all it can be, [-pi, pi]. A
// quotient past IV_BIG is unbounded, and atan's unbounded ends are +-pi/2.
fn iv_atan2(a: vec2f, b: vec2f) -> vec2f {
  let all = iv_hull(iv_neg(A_PI), A_PI);
  let right = b.x > 0.0;
  if !right && !(a.x > 0.0) && !(a.y < 0.0) {
    return all;
  }
  let t = iv_atan(iv_div(select(b, a, right), select(a, b, right)));
  let off = select(select(iv_neg(A_PI2), A_PI2, a.x > 0.0), vec2f(0.0), right);
  return iv_meet(iv_add(off, select(iv_neg(t), t, right)), all);
}
// The kernel's power (graph.rs `pow_f64`) a^n for a whole n, |n| < 64, by
// squaring: an even power of |a| (its ranges' products rising), an odd one
// a times that; a negative one 1 over it, where that may be 0 (0 among
// it) unbounded: the kernel's pow(0, -n) is +infinity, not division's 0.
// (Past double's reach the kernel's value is the infinity, which an
// unbounded end holds; the old rule took 0 in there: round eight.)
fn iv_powi(a: vec2f, n: i32) -> vec2f {
  if n == 0 {
    return vec2f(1.0);
  }
  let m = u32(abs(n));
  let e = iv_powe(iv_abs(a), m & ~1u);
  var r = select(e, iv_mul(a, e), (m & 1u) == 1u);
  if n < 0 {
    if !(r.x > 0.0 || r.y < 0.0) {
      return iv_all();
    }
    r = iv_div(vec2f(1.0), r);
  }
  return r;
}
// x^m for x >= 0 (an interval of them), m even or 0, by squaring.
fn iv_powe(x: vec2f, m: u32) -> vec2f {
  var r = vec2f(1.0);
  var b = x;
  var k = m;
  loop {
    if k == 0u {
      break;
    }
    if (k & 1u) != 0u {
      r = iv_mul(r, b);
    }
    k = k >> 1u;
    if k != 0u {
      b = iv_sq(b);
    }
  }
  return r;
}
// The kernel's pow(a, b), nothing known of b: where a is surely above
// IV_LEAST, exp2(b log2 a) (an unbounded b: [0, unbounded], which holds
// the kernel's 0, 1 and +infinity); else all it can be (0 for a negative
// base to a power not whole, +infinity for 0 to a negative one).
fn iv_pow(a: vec2f, b: vec2f) -> vec2f {
  if !(a.x >= IV_LEAST) {
    return iv_all();
  }
  return iv_exp2(iv_mul(b, iv_log2(a)));
}
// emax: where max(a, b) > 0, sqrt(max(a,0)^2 + max(b,0)^2), else max(a,
// b); where the switch may be inside, either (the two meet at it).
fn iv_emax(a: vec2f, b: vec2f) -> vec2f {
  let m = iv_max(a, b);
  let p = iv_sqrt(iv_add(iv_sq(iv_max(a, vec2f(0.0))), iv_sq(iv_max(b, vec2f(0.0)))));
  return select(select(iv_hull(m, p), m, m.y <= 0.0), p, m.x > 0.0);
}

// ---- Slope ranges (`_drange`) ----
// How far a stretch's value may jump beside what its slope's range says
// (`_drange` sets it, its high end): its change over the stretch is the
// slope's range times the stretch's length, give or take this. Unbounded:
// unknown.
var<private> dr_jump: f32 = 0.0;
// A floor's steps over r: none where r is one whole number's, else how many.
fn dr_jfloor(r: vec2f) -> vec2f {
  let f = iv_floor(r);
  return iv_hull(vec2f(0.0), iv_sub(iv_exact(f.y), iv_exact(f.x)));
}
// The range of a step's slope along a direction over a box, by the chain
// rule on the ranges of its operands and their slopes; all it can be
// (`iv_all`) where the step may jump or its slope has no bound.
fn dr_abs(r: vec2f, q: vec2f) -> vec2f {
  return select(select(iv_hull(q, iv_neg(q)), iv_neg(q), r.y < 0.0), q, r.x > 0.0);
}
fn dr_sqrt(r: vec2f, q: vec2f) -> vec2f {
  if r.y <= 0.0 || iv_zero(q) {
    return vec2f(0.0);
  }
  if r.x > IV_LEAST {
    return iv_mul(q, iv_div(vec2f(0.5), iv_sqrt(r)));
  }
  return iv_all();
}
// (ln is 0 for a negative argument and -infinity at 0: a stretch whose
// argument may reach 0 jumps there, all it can be.)
fn dr_log(r: vec2f, q: vec2f) -> vec2f {
  if r.y < 0.0 || iv_zero(q) {
    return vec2f(0.0);
  }
  if r.x > 0.0 {
    return iv_div(q, r);
  }
  return iv_all();
}
fn dr_div(ra: vec2f, qa: vec2f, rb: vec2f, qb: vec2f) -> vec2f {
  if iv_zero(rb) {
    return vec2f(0.0);
  }
  return iv_div(iv_sub(iv_mul(qa, rb), iv_mul(ra, qb)), iv_sq(rb));
}
// min(a, b): a's slope where a is below b throughout, b's where above, else either.
fn dr_min(ra: vec2f, qa: vec2f, rb: vec2f, qb: vec2f) -> vec2f {
  return select(select(iv_hull(qa, qb), qb, rb.y < ra.x), qa, ra.y < rb.x);
}
fn dr_union(a: vec4f, b: vec4f) -> vec4f {
  return vec4f(iv_min(a.xy, b.xy), dr_min(a.xy, a.zw, b.xy, b.zw));
}
fn dr_cut(a: vec4f, b: vec4f) -> vec4f {
  return vec4f(iv_max(a.xy, b.xy), dr_min(iv_neg(a.xy), a.zw, iv_neg(b.xy), b.zw));
}
// atan2's slope, (b qa - a qb) / (a^2 + b^2), where the box leaves out the
// cut along negative b and the origin (as iv_atan2).
fn dr_atan2(ra: vec2f, qa: vec2f, rb: vec2f, qb: vec2f) -> vec2f {
  if rb.x > 0.0 || ra.x > 0.0 || ra.y < 0.0 {
    return iv_div(iv_sub(iv_mul(rb, qa), iv_mul(ra, qb)), iv_add(iv_sq(ra), iv_sq(rb)));
  }
  return iv_all();
}
fn dr_powi(ra: vec2f, qa: vec2f, n: i32) -> vec2f {
  if n == 0 {
    return vec2f(0.0);
  }
  return iv_mul(iv_mul(iv_exact(f32(n)), iv_powi(ra, n - 1)), qa);
}
fn dr_pow(ra: vec2f, qa: vec2f, rb: vec2f, qb: vec2f, r: vec2f) -> vec2f {
  if ra.x > IV_LEAST {
    return iv_mul(r, iv_add(iv_mul(rb, iv_div(qa, ra)), iv_mul(iv_log(ra), qb)));
  }
  return iv_all();
}
// emax's slope is a's times a weight in [0, 1] plus b's times another.
fn dr_emax(qa: vec2f, qb: vec2f) -> vec2f {
  return iv_add(iv_hull(qa, vec2f(0.0)), iv_hull(qb, vec2f(0.0)));
}
