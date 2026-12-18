// A box's record's steps, from its first word (shapes.rs `steps_code`).
fn changing_rec_steps(w: u32) -> u32 {
  let c = w >> 16u;
  if c < 0x8000u {
    return c;
  }
  return (0x800u | (c & 0x7ffu)) << (((c >> 11u) & 15u) + 4u);
}
// What `steps` of formula k cost, in steps of shader code (what a unit of
// work is made of: shapes.rs STEPS_PER_UNIT): as many where the formula is
// shader code, more where the interpreter runs it (interp.rs `COST`); to
// 2^28, so eight points of it stay in 32 bits.
fn changing_cost(steps: u32, k: u32) -> u32 {
  let c = changing_step_cost(k);
  return min(steps, 0xfffffffu / c) * c;
}
var<private> cb_rec: u32;
var<private> cb_p: vec3f;
var<private> cb_md: vec3f;
var<private> cb_span: f32;
var<private> cb_entered: bool;
var<private> cb_far: f32;
var<private> cross_result: f32;
// What the quick march proved of a stretch it left to the proving march:
// [0, quick_done) (the formula pass starts the proving march there).
var<private> quick_done: f32 = 0.0;
// Where a band of values within rounding of zero began (-1: none), along
// the stretch: the quick and proving marches' `changing_cross`.
var<private> cross_band: f32 = -1.0;
// The ray a march is given is the box's point and way as the GPU holds them
// (shader.wgsl try_box `pm`, `md`; the formula pass's box record): `cross_p0`
// and md. Every point the march asks is p0 + md (a + q), a where the march
// starts along the box's ray (0 in the walk, a piece's start in the formula
// pass: `cross_from`), q along its stretch: worked out on intervals
// (PRELUDE's primitives), the box the point is in, coordinate by
// coordinate (`cross_x`, `cross_y`, `cross_z`), which the formula's range
// is taken over (round six of the review, finding 2: a point at z = 1e6
// rounded onto the plane z = 999999.75 itself).
var<private> cross_p0: vec3f = vec3f(0.0);
var<private> cross_a: f32 = 0.0;
var<private> cross_x: vec2f;
var<private> cross_y: vec2f;
var<private> cross_z: vec2f;
fn cross_at(md: vec3f, q: f32) {
  let t = iv_add(iv_exact(cross_a), iv_exact(q));
  cross_x = iv_add(iv_exact(cross_p0.x), iv_mul(iv_exact(md.x), t));
  cross_y = iv_add(iv_exact(cross_p0.y), iv_mul(iv_exact(md.y), t));
  cross_z = iv_add(iv_exact(cross_p0.z), iv_mul(iv_exact(md.z), t));
}
// The march from a along the box's ray from its point p0 (the march is
// then given p0 as its p).
fn cross_from(p0: vec3f, a: f32) {
  cross_p0 = p0;
  cross_a = a;
}
// The march's own proofs, on PRELUDE's primitives (a stretch it calls
// empty is no longer than what its numbers prove: every quotient and end
// rounded the safe way).
// A box's slope bound from its word (`prg[4 rec + 3]`, the file's single):
// one whose exponent bits are all ones (an infinity, NaN: none given) or
// whose sign is set is 0, none, decided on its bits before any float
// operation reads it (PRELUDE's rule: no infinity or NaN reaches the bound
// arithmetic, WGSL 15.7).
fn lip_of(w: u32) -> f32 {
  return bitcast<f32>(select(w, 0u, (w & 0x7f800000u) == 0x7f800000u || (w & 0x80000000u) != 0u));
}
// The slope along md at most: lip |md|.
fn pr_reach(lip: f32, md: vec3f) -> vec2f {
  let m2 = iv_add(iv_add(iv_sq(iv_exact(md.x)), iv_sq(iv_exact(md.y))), iv_sq(iv_exact(md.z)));
  return iv_mul(iv_exact(lip), iv_sqrt(m2));
}
// How far a value at least `lo` proves empty, the slope at most `reach`:
// lo / reach, rounded down (0 or less: nothing).
fn pr_step(lo: f32, reach: vec2f) -> f32 {
  return iv_div(iv_exact(lo), reach).x;
}
// x + s, rounded down: where a stretch proved from x for s ends.
fn pr_on(x: f32, s: f32) -> f32 {
  return iv_add(iv_exact(x), iv_exact(s)).x;
}
// Whether what the values at xp and x (their ranges' low ends lop, lo)
// prove from each end, over the slope bound, covers [xp, x].
fn pr_cover(lop: f32, lo: f32, reach: vec2f, xp: f32, x: f32) -> bool {
  let s = iv_add(iv_div(iv_exact(lop), reach), iv_div(iv_exact(lo), reach));
  return s.x >= iv_sub(iv_exact(x), iv_exact(xp)).y;
}
// A value's low end less a jump, rounded down.
fn pr_less(lo: f32, jump: f32) -> f32 {
  return iv_sub(iv_exact(lo), iv_exact(jump)).x;
}
// Whether a value at least fe at x, falling at most -slope_lo a unit,
// stays above 0 to x2.
fn pr_holds(fe: f32, slope_lo: f32, x: f32, x2: f32) -> bool {
  let len = iv_sub(iv_exact(x2), iv_exact(x));
  return iv_add(iv_exact(fe), iv_mul(iv_min(iv_exact(slope_lo), vec2f(0.0)), len)).x > 0.0;
}
// How far a value at least fe proves on, the slope at least slope_lo < 0:
// fe / -slope_lo, rounded down.
fn pr_reach_at(fe: f32, slope_lo: f32) -> f32 {
  return iv_div(iv_exact(fe), iv_neg(iv_exact(slope_lo))).x;
}
// Where a march found its crossing, along its stretch (`cross_hit`), and
// that as a fraction of the stretch (its answer).
var<private> cross_hit: f32 = 0.0;
var<private> cross_started_in: bool = false;
fn cross_found(at: f32, span: f32) -> f32 {
  cross_hit = at;
  return at / max(span, 1e-20);
}
// The depth of a sure hit (round seven of the review, finding 2): the box's
// distance from the eye `tin` (a single, the walk's: the ray as held) plus
// the crossing `c` along the box's ray (a single within one rounding of
// its value: a piece's start plus the march's crossing in it). Its real
// value's interval, as a value and how far the interval's ends are from it
// (`iv_midrad`): the depth is sure only where that is at most
// DEPTH_ROUNDING (the formula pass's settling says the pixel unsure
// otherwise). With the march's own 0.008 (CHANGING_CONFIRM and its
// halving, BAND_EXCUSE) and the choice between boxes by their sums as
// singles (a unit of the depth, under 0.0005 mm there), a sure depth is
// within 0.01 mm. A single's unit is 2^-23 of it; two roundings and their
// bound's own: past about 4 m from the eye a depth is unsure.
const DEPTH_ROUNDING: f32 = 0.0015;
fn depth_of(tin: f32, c: f32) -> vec2f {
  iv_begin();
  return iv_midrad(iv_add(iv_exact(tin), iv_single(c, 1.0)));
}
// (The same of a piece's start a and its crossing at: a + at, as the
// formula pass adds them, then the depth.)
fn depth_from(tin: f32, a: f32, at: f32) -> vec2f {
  return depth_of(tin, a + at);
}
fn cross_begin(rec: u32, p: vec3f, md: vec3f, span: f32, entered: bool, far: f32) {
  cross_from(p, 0.0);
  cb_rec = rec;
  cb_p = p;
  cb_md = md;
  cb_span = span;
  cb_entered = entered;
  cb_far = far;
}
fn cross_turn() -> bool {
  cross_result = changing_cross(cb_rec, cb_p, cb_md, cb_span, cb_entered, cb_far);
  return true;
}
