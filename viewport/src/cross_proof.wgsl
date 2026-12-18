// The proving march (shapes.rs `Cross::Proof`): what the rounds after a
// picture's first draw the pixels the quick march left with. It passes no
// stretch of a box it has not proved empty or looked at every `stop`, and
// says the pixel is unsure where it cannot (shapes.rs `changing_cross`'s
// rules, round four of the review). Its proofs:
// 1. The low end of a point's range (`changing_range` over the box the
//    point is in, `cross_at`; interval arithmetic, PRELUDE's primitives),
//    over the box's slope bound: empty that far (`pr_step`). A point whose
//    range is unbounded proves nothing; its sign is not trusted (a crossing
//    there is confirmed or unsure, a stretch passed on it a band).
// 2. Over a stretch [x, x + w], the formula's range and the range of its
//    slope along the ray (`changing_drange`: interval arithmetic carried
//    through the chain rule, made shader code) over the hull of its ends'
//    boxes: empty where the range is above zero; empty where the value at
//    x (its range's low end) is more than the slope's least times the
//    stretch (`pr_holds`) (a slope bound of the stretch
//    alone: no box bound needed, and near a surface the ray only grazes,
//    the slope's range shrinks with the stretch, so a few such steps pass
//    what a box bound passes in hundreds); and where the slope is below
//    zero throughout and the far end clearly inside, there is exactly one
//    crossing, found by halving.
// What none of them settles is halved down to CHANGING_NEAR and looked at
// as before (a change of sign at a stretch's end; at `stop`, passed); past
// CHANGING_PROVE turns the box is sampled and unsure; a crossing whose value
// is within rounding of zero stands where a point up to CHANGING_CONFIRM on
// is clearly inside, else it is unsure. Each stretch proved is passed with
// its end rounded down (`pr_on`), or at the very single its range's box
// was made from.
const CROSS_GRAIN: f32 = 1.0 / 1048576.0;
const CHANGING_MOST: u32 = 4096u;
const CHANGING_PROVE: u32 = 64u;
const CHANGING_SAMPLE: f32 = 0.02;
const CHANGING_NEAR: f32 = 0.005;
const CHANGING_EYE_STOP: f32 = 0.0001;
const CHANGING_CLOSE: f32 = 1e-4;
const CHANGING_CONFIRM: f32 = 0.0078;
// (What a stretch's slope range costs, in points' worth, and a point's
// value with its bound: shapes.rs DRANGE_COST, ERR_COST, put in front. A
// range end past IV_BIG is unbounded: no proof uses one.)
fn changing_units(steps: u32, points: u32) -> u32 {
  return (steps * points + CHANGING_STEPS_PER_UNIT - 1u) / CHANGING_STEPS_PER_UNIT;
}
var<private> cross_any: bool = false;
// (A moving picture's eye ray, formula_march.wgsl: only the sampling march,
// cross_sampling.wgsl, takes it to close in coarser.)
var<private> cross_fast: bool = false;
var<private> changing_unsure: bool = false;
var<private> changing_defer: bool = false;
// What a turn asks.
const P_AT: u32 = 0u;      // the value at x
const P_OVER: u32 = 1u;    // the range and slope range over [x, x + w]
const P_END: u32 = 2u;     // the value at x + w (the slope below zero throughout)
const P_LOOK: u32 = 3u;    // nothing proves [x, lim]: its sign every `stop`
const P_CLOSE: u32 = 4u;   // closing in on [lo, hi]
const P_CONFIRM: u32 = 5u; // further on, a crossing within rounding of zero
const P_SAMPLE: u32 = 6u;  // past CHANGING_PROVE turns: sampled, unsure
// A stretch passed on values at or above zero but within their rounding of
// it (a sign looked at every `stop`, a falling stretch's end, a rising one's
// start) may hide a graze shallower than rounding, which a reference in
// double calls a wall: where that began is `cross_band`, which the pass
// weighs against the ray's answer (shader.wgsl `band_unsure`).
fn changing_cross(rec: u32, p: vec3f, md: vec3f, span: f32, entered: bool, far: f32) -> f32 {
  cross_started_in = false;
  cross_band = -1.0;
  return changing_cross_once(rec, p, md, span, entered, far);
}
fn changing_cross_once(rec: u32, p: vec3f, md: vec3f, span: f32, entered: bool, far: f32) -> f32 {
  let r4 = rec;
  let k = geo_word(r4 + 1u) & 0x7fffffffu;
  let pieces = geo_word(r4 + 2u);
  let lip = lip_of(geo_word(r4 + 3u));
  let steps = changing_rec_steps(geo_word(r4));
  iv_begin();
  // (Every point the march asks is from p, `cross_a` along: cross_at.)
  cross_p0 = p;
  let reach = select(vec2f(0.0), pr_reach(lip, md), lip > 0.0 && lip < 3.0e38);
  changing_unsure = false;
  changing_defer = false;
  let whole = changing_whole(k);
  let whole_steps = select(steps, whole.y, whole.y > 0u);
  let stop = select(max(CHANGING_EYE_STOP, span * CROSS_GRAIN), max(CHANGING_NEAR, span * CROSS_GRAIN), cross_any);
  var state = P_AT;
  var flip = 1.0;
  var x = 0.0;        // proved empty (or looked at) before here
  var f = 0.0;        // a value there (flipped; a hint of its sign), its range's low end
  var e = 0.0;
  var xw = 0.0;       // the stretch's end, as its range's box was made
  var w = span;       // the stretch the next slope range is over
  var y = 0.0;        // where a value is asked other than x
  var lo = 0.0;       // closing in
  var hi = 0.0;
  var flo = 0.0;
  var fhi = 0.0;
  var shallow = false;
  var neg = 0.0;
  var found = 0.0;
  var ahead = 0.0;
  var confirm_range = false;
  var at = -1.0;      // a crossing, as found (-1 none yet)
  var lim = 0.0;      // the end of a stretch looked at every `stop` (P_LOOK)
  var credit = 0u;
  for (var turn = 0u; turn < CHANGING_MOST; turn++) {
    if turn == CHANGING_PROVE && state != P_CLOSE && state != P_CONFIRM {
      // (Proved for long enough: sampled from x, unsure.)
      changing_unsure = true;
      state = P_SAMPLE;
      y = x;
      flo = f;
    }
    if cross_any && state == P_CONFIRM && y > far {
      changing_unsure = true;
      return 2.0;
    }
    let ranged = state == P_OVER || (state == P_CONFIRM && confirm_range);
    let past = state == P_CONFIRM && y > span;
    let kk = select(k, whole.x, past);
    let kp = select(pieces, 0xffffffffu, past);
    let ks = select(steps, whole_steps, past);
    // (Each turn's evaluation paid for before it runs, as it is: what was
    // paid in whole units beyond it carried to the next turn.)
    let need = ks * select(CHANGING_ERR_COST, CHANGING_DRANGE_COST, ranged);
    if credit < need {
      let units = (need - credit + CHANGING_STEPS_PER_UNIT - 1u) / CHANGING_STEPS_PER_UNIT;
      if !changing_pay(units) {
        return -1.0;
      }
      credit += units * CHANGING_STEPS_PER_UNIT;
    }
    credit -= need;
    // Ask: the value at `q` (x, or y), or the ranges over [x, x + w] (or,
    // confirming, the range at y).
    let q = select(y, x, state == P_AT);
    var v = 0.0;        // the value asked (a hint of its sign), its range's ends
    var vlo = IV_NEG_INF;
    var vhi = IV_INF;
    var rr = vec4f(0.0);
    var jump = 0.0;
    if ranged {
      let x0 = select(x, y, state == P_CONFIRM);
      xw = select(min(x + w, span), y, state == P_CONFIRM);
      cross_at(md, x0);
      let bx = cross_x;
      let by = cross_y;
      let bz = cross_z;
      cross_at(md, xw);
      rr = changing_drange(kk, iv_hull(bx, cross_x), iv_hull(by, cross_y), iv_hull(bz, cross_z), md, kp);
      rr = select(rr, vec4f(iv_neg(rr.xy), iv_neg(rr.zw)), flip < 0.0);
      jump = dr_jump;
    } else {
      cross_at(md, q);
      let rg = changing_range(kk, cross_x, cross_y, cross_z, kp);
      let fr = select(rg, iv_neg(rg), flip < 0.0);
      vlo = fr.x;
      vhi = fr.y;
      v = select(fr.x * 0.5 + fr.y * 0.5, 0.0, !iv_known(fr));
    }
    var ask_at = false;  // the value at x next
    switch state {
      case P_AT: {
        e = vlo;
        if v < 0.0 {
          if turn == 0u && !(entered || cross_any) {
            // (Starts in material: where it leaves it.)
            flip = -1.0;
            v = -v;
            e = -vhi;
          } else {
            // (x is a point nothing before was passed unproved: the
            // crossing is at it, or since the last value, by the bound.)
            cross_started_in = turn == 0u;
            shallow = vhi > 0.0;
            neg = x;
            at = x;
          }
        }
        f = v;
      }
      case P_OVER: {
        // What the stretch's ranges prove.
        // (The value at x less its rounding and what the stretch may jump by:
        // the slope's range bounds the rest.)
        let fe = pr_less(e, jump);
        if rr.x > 0.0 || (rr.z >= 0.0 && ((f >= 0.0 && jump == 0.0) || fe > 0.0)) {
          // (Above zero throughout; or rising throughout from a point not
          // inside, so no crossing into material in it: where that point
          // is within its rounding of zero, a band.)
          if !(rr.x > 0.0) && !(fe > 0.0) && cross_band < 0.0 {
            cross_band = x;
          }
          x = xw;
          w = 2.0 * w;
          ask_at = true;
        } else if rr.y < 0.0 {
          // (Inside throughout: the crossing is where it starts.)
          at = x;
          neg = x;
          shallow = false;
        } else if fe > 0.0 && rr.z < 0.0 && rr.z >= -IV_BIG && pr_holds(fe, rr.z, x, xw) {
          x = xw;
          w = 2.0 * w;
          ask_at = true;
        } else if fe > 0.0 && rr.z < 0.0 && rr.z >= -IV_BIG && fe >= -rr.z * 0.25 * w {
          // (The value proves part of the stretch: that far, the next
          // stretch twice it.)
          let s = min(pr_reach_at(fe, rr.z), w);
          x = pr_on(x, s);
          w = 2.0 * s;
          ask_at = true;
        } else if rr.w < 0.0 && jump == 0.0 {
          // (Falling throughout: its far end's value says whether there is
          // its one crossing.)
          state = P_END;
          y = xw;
        } else if w > max(CHANGING_NEAR, stop) {
          w = 0.5 * w;
        } else {
          // (Nothing proves even CHANGING_NEAR: a ray within rounding of a
          // surface it grazes. Its sign every `stop`.)
          lim = x + w;
          state = P_LOOK;
          y = min(x + CHANGING_CLOSE, lim);
        }
      }
      case P_END: {
        if vhi <= 0.0 && (!cross_any || y < far || v < 0.0) {
          // (Clearly inside at the end of a stretch the formula falls over
          // throughout: its one crossing is in it. Its start's sign not
          // trusted: a band from there.)
          shallow = false;
          if e <= 0.0 && cross_band < 0.0 {
            cross_band = x;
          }
          if cross_any {
            at = x;
          } else {
            lo = x;
            hi = y;
            flo = f;
            fhi = v;
            state = P_CLOSE;
          }
        } else if v >= 0.0 {
          // (Falling throughout and not inside at its end: no crossing in
          // it, but within rounding at the end (a band); on from there.)
          if vlo <= 0.0 && cross_band < 0.0 {
            cross_band = x;
          }
          x = y;
          f = v;
          e = vlo;
          state = P_OVER;
          w = min(w, span - x);
        } else {
          // (A crossing within rounding of zero: closed in on, confirmed further on.)
          shallow = true;
          neg = y;
          if cross_any {
            at = x;
          } else {
            lo = x;
            hi = y;
            flo = f;
            fhi = v;
            state = P_CLOSE;
          }
        }
      }
      case P_LOOK: {
        if v < 0.0 {
          // (A change of sign in a stretch at most `stop` long: the crossing.)
          shallow = vhi > 0.0;
          neg = y;
          if cross_any {
            at = x;
          } else {
            lo = x;
            hi = y;
            flo = f;
            fhi = v;
            state = P_CLOSE;
          }
        } else {
          // (Its ends alike: passed (what it may hide is a sliver thinner
          // than `stop` along the ray); unsure where that is longer than an
          // eye's, a lamp's.)
          changing_unsure = changing_unsure || y - x > CHANGING_EYE_STOP * 1.001;
          if vlo <= 0.0 && cross_band < 0.0 {
            cross_band = x;
          }
          x = y;
          f = v;
          e = vlo;
          if x >= lim {
            state = P_OVER;
            w = 2.0 * CHANGING_NEAR;
          } else {
            y = min(x + CHANGING_CLOSE, lim);
          }
        }
      }
      case P_CLOSE: {
        // (A sign within its value's bound of zero is not trusted: passed
        // on it, a band from there (the hit unsure unless near it); taken
        // as inside, the crossing must be confirmed further on.)
        if v < 0.0 {
          hi = y;
          fhi = v;
          if vhi > 0.0 {
            shallow = true;
            neg = y;
          }
        } else {
          lo = y;
          flo = v;
          if vlo <= 0.0 && cross_band < 0.0 {
            cross_band = y;
          }
        }
      }
      case P_CONFIRM: {
        // (A point within CHANGING_CONFIRM on clearly inside, its value
        // below its rounding or its range below zero: the crossing stands.
        // None: a graze the rounding made, unsure.)
        let inside = select(vhi <= 0.0 && (!cross_any || y < far || v < 0.0), rr.y < 0.0, confirm_range);
        if inside || (confirm_range && ahead >= CHANGING_CONFIRM) {
          changing_unsure = changing_unsure || !inside;
          return cross_found(found, span);
        } else if !confirm_range {
          confirm_range = true;
        } else {
          confirm_range = false;
          ahead = min(2.0 * ahead, CHANGING_CONFIRM);
          y = neg + ahead;
        }
      }
      default: {
        // (Sampled, unsure.)
        if v < 0.0 {
          shallow = vhi > 0.0;
          neg = y;
          if cross_any || y == x {
            at = x;
          } else {
            lo = x;
            hi = y;
            fhi = v;
            state = P_CLOSE;
          }
        } else if y >= span || y >= far {
          return 2.0;
        } else {
          x = y;
          flo = v;
          y = min(y + CHANGING_SAMPLE, span);
        }
      }
    }
    if state == P_CLOSE && at < 0.0 {
      if hi - lo > CHANGING_CLOSE {
        y = lo + 0.5 * (hi - lo);
      } else {
        at = clamp(lo + (hi - lo) * max(flo, 0.0) / max(max(flo, 0.0) - fhi, 1e-30), lo, hi);
      }
    }
    if at >= 0.0 {
      if !shallow || state == P_CONFIRM {
        return cross_found(at, span);
      }
      // (Within rounding of zero: a point further on, CHANGING_CLOSE then
      // twice as far, its value then its range, past the box's end the
      // part's whole formula's.)
      state = P_CONFIRM;
      found = at;
      at = -1.0;
      ahead = CHANGING_CLOSE;
      confirm_range = false;
      y = neg + ahead;
      continue;
    }
    if state == P_AT || ask_at {
      if ask_at {
        state = P_AT;
        if x >= span || x >= far {
          return 2.0;
        }
        continue;
      }
      // A value at x, not inside: on by the box's slope bound where it
      // proves a stretch worth it, else the ranges over a stretch.
      if x >= span || x >= far {
        return 2.0;
      }
      let sl = select(0.0, pr_step(e, reach), reach.x > 0.0);
      // (Empty to the end only where x + sl, rounded down, reaches it.)
      if pr_on(x, sl) >= span {
        return 2.0;
      }
      if sl >= CHANGING_NEAR && sl >= 0.25 * w {
        x = pr_on(x, sl);
        w = max(w, 2.0 * sl);
      } else {
        w = clamp(w, stop, span - x);
        state = P_OVER;
      }
    } else if state == P_OVER {
      w = min(w, span - x);
      if x >= span || x >= far {
        return 2.0;
      }
    }
  }
  // (Out of turns: unsure, a wall taken where it got to.)
  changing_unsure = true;
  return cross_found(x, span);
}
