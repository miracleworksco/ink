// The quick march (shapes.rs `Cross::Quick`): what the proving march proves
// with a point's value alone, and nothing else.
// Proofs: the low end of a point's range (`changing_range` over the box
// the point is in, `cross_at`: interval arithmetic, PRELUDE's primitives)
// over the box's slope bound (`pr_step`); a step that much longer where
// both its ends' values cover it (CHANGING_OVER, `pr_cover`); near a
// surface, a point CHANGING_BRACKET on clearly inside (its range at or
// below 0) puts the first crossing in the stretch between, closed in on by
// halving. Each stretch proved is passed with its end rounded down
// (`pr_on`). Where it would need more (a box with no slope bound, a
// point whose bound is unknown, a crossing within rounding of zero that no
// point up to CHANGING_CONFIRM on confirms, or more than QUICK_TURNS
// turns) it leaves the box to the proving
// march: `changing_defer` is set, the box is passed, and the pass decides
// afterwards whether that matters (a hit nearer than the box stands;
// otherwise the pixel is drawn again by the proving march: shader.wgsl
// DEFER).
const QUICK_TURNS: u32 = 64u;
const CHANGING_CLOSE: f32 = 1e-4;
const CHANGING_CONFIRM: f32 = 0.0078;
const CHANGING_BRACKET: f32 = 0.008;
const CHANGING_OVER: f32 = 1.6;
fn changing_units(steps: u32, points: u32) -> u32 {
  return (steps * points + CHANGING_STEPS_PER_UNIT - 1u) / CHANGING_STEPS_PER_UNIT;
}
var<private> cross_any: bool = false;
// (A moving picture's eye ray, formula_march.wgsl: only the sampling march,
// cross_sampling.wgsl, takes it to close in coarser.)
var<private> cross_fast: bool = false;
var<private> changing_unsure: bool = false;
// The box was left to the proving march (shader.wgsl `defer_from`).
var<private> changing_defer: bool = false;
// Where the values stayed at or above zero but within their rounding of it
// (a graze shallower than rounding may hide there): `cross_band`, which the
// pass weighs against the ray's answer (shader.wgsl `band_unsure`).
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
  let reach = pr_reach(lip, md);
  changing_defer = false;
  changing_unsure = false;
  quick_done = 0.0;
  if !(lip > 0.0 && lip < 3.0e38) || !iv_known(reach) {
    changing_defer = true;
    return 2.0;
  }
  let whole = changing_whole(k);
  let whole_steps = select(steps, whole.y, whole.y > 0u);
  var flip = 1.0;
  var x = 0.0;
  var xp = 0.0;       // the point before, its value and its range's low end
  var fp = 0.0;
  var flop = 0.0;
  var lo = 0.0;       // closing in: where, and the values' hints there
  var hi = 0.0;
  var blo = 0.0;
  var bhi = 0.0;
  // 0 stepping, 1 closing in, 2 confirming a shallow crossing, 3 looking
  // CHANGING_BRACKET ahead, 4 a step CHANGING_OVER times what its start proves
  var phase = 0u;
  var shallow = false; // the crossing was found by a value within rounding of zero, at `neg`
  var neg = 0.0;
  var found = 0.0;
  var ahead = 0.0;
  var credit = 0u;
  var ahead_after = 0.0;
  var over = CHANGING_OVER;
  var proved = 0.0;
  var turn = 0u;
  for (; turn < QUICK_TURNS; turn++) {
    if cross_any && phase == 2u && x > far {
      break;
    }
    let past = phase == 2u && x > span;
    let kk = select(k, whole.x, past);
    let kp = select(pieces, 0xffffffffu, past);
    let ks = select(steps, whole_steps, past);
    // (A point's value with its bound costs CHANGING_ERR_COST of its value
    // alone: paid for before it runs, as it is, what was paid in whole
    // units beyond it carried to the next turn.)
    let need = ks * CHANGING_ERR_COST;
    if credit < need {
      let units = (need - credit + CHANGING_STEPS_PER_UNIT - 1u) / CHANGING_STEPS_PER_UNIT;
      if !changing_pay(units) {
        return -1.0;
      }
      credit += units * CHANGING_STEPS_PER_UNIT;
    }
    credit -= need;
    // (The value and what it may be off by; unknown: left to the proving
    // march, which may prove it by ranges.)
    cross_at(md, x);
    let rg = changing_range(kk, cross_x, cross_y, cross_z, kp);
    if !iv_known(rg) {
      changing_defer = true;
      return 2.0;
    }
    // (Its range, flipped where the ray looks for where it leaves material;
    // f a value within it, a hint of the sign only.)
    let fr = select(rg, iv_neg(rg), flip < 0.0);
    var flo = fr.x;
    var fhi = fr.y;
    var f = fr.x * 0.5 + fr.y * 0.5;
    var at = -1.0;
    let confirmed = fhi <= 0.0 && (!cross_any || x < far || f < 0.0);
    if phase == 2u {
      // (A point further on clearly inside: the crossing stands.)
      if confirmed {
        return cross_found(found, span);
      }
      if ahead >= CHANGING_CONFIRM {
        break;
      }
      ahead = min(2.0 * ahead, CHANGING_CONFIRM);
      x = neg + ahead;
      continue;
    }
    if phase == 3u || phase == 4u {
      let start = select(xp, pr_on(xp, proved), phase == 4u);
      if phase == 4u && f >= 0.0 && pr_cover(flop, flo, reach, xp, x) {
        // (Both ends' values cover the step: on from here.)
        phase = 0u;
      } else if confirmed && x - start <= CHANGING_BRACKET {
        // (Clearly inside within CHANGING_BRACKET of what is proved: the
        // first crossing is between, put there by halving.)
        shallow = false;
        if cross_any {
          return cross_found(start, span);
        }
        lo = start;
        hi = x;
        blo = select(fp, 0.0, phase == 4u);
        bhi = f;
        phase = 1u;
        x = lo + 0.5 * (hi - lo);
        continue;
      } else {
        // (Not: the steps go on from what the point before proved.)
        if phase == 3u {
          ahead_after = x;
          let sp = pr_step(flop, reach);
          x = min(select(xp + CHANGING_CLOSE, pr_on(xp, sp), sp >= CHANGING_CLOSE), span);
        } else {
          over = 1.0;
          x = pr_on(xp, proved);
        }
        phase = 0u;
        continue;
      }
    }
    if phase == 1u {
      // (A sign within its value's bound of zero is not trusted: passed on
      // it, a band; taken as inside, the crossing is confirmed further on.)
      if f < 0.0 {
        hi = x;
        bhi = f;
        if fhi > 0.0 {
          shallow = true;
          neg = x;
        }
      } else {
        lo = x;
        blo = f;
        if flo <= 0.0 && cross_band < 0.0 {
          cross_band = x;
        }
      }
      if hi - lo > CHANGING_CLOSE {
        x = lo + 0.5 * (hi - lo);
        continue;
      }
      at = clamp(lo + (hi - lo) * max(blo, 0.0) / max(max(blo, 0.0) - bhi, 1e-30), lo, hi);
    } else if f < 0.0 {
      shallow = fhi > 0.0;
      neg = x;
      if turn == 0u && !(entered || cross_any) {
        // (Starts in material: where it leaves it.)
        flip = -1.0;
        f = -f;
        // (Its range flipped too.)
        let lo0 = flo;
        flo = -fhi;
        fhi = -lo0;
        shallow = false;
      } else if turn == 0u {
        cross_started_in = true;
        at = 0.0;
      } else if cross_any {
        at = xp;
      } else {
        lo = xp;
        hi = x;
        blo = fp;
        bhi = f;
        phase = 1u;
        x = lo + 0.5 * (hi - lo);
        if hi - lo > CHANGING_CLOSE {
          continue;
        }
        at = clamp(lo + (hi - lo) * max(blo, 0.0) / max(max(blo, 0.0) - bhi, 1e-30), lo, hi);
      }
    }
    if at >= 0.0 {
      if !shallow {
        return cross_found(at, span);
      }
      // (Within rounding of zero: a point up to CHANGING_CONFIRM on must be
      // clearly inside.)
      phase = 2u;
      found = at;
      ahead = CHANGING_CLOSE;
      x = neg + ahead;
      continue;
    }
    // Clear of the surface at x: step as far as the bound proves empty.
    // (At or above zero within its rounding: where the band began.)
    if flo <= 0.0 && cross_band < 0.0 {
      cross_band = x;
    }
    if x >= span || x >= far {
      return 2.0;
    }
    let step = pr_step(flo, reach);
    // (Empty to the end only where x + step, rounded down, reaches it: a
    // raw span - x could round past what the bound proves.)
    if pr_on(x, step) >= span {
      return 2.0;
    }
    // ([0, x) proved empty or looked at, and the bound proves `step` on;
    // not past a band of values within rounding.)
    if cross_band < 0.0 {
      quick_done = max(quick_done, pr_on(x, max(step, 0.0)));
    }
    xp = x;
    fp = f;
    flop = flo;
    if step < CHANGING_BRACKET && x >= ahead_after && x + CHANGING_BRACKET <= span {
      // (Near a surface: a point CHANGING_BRACKET on, clearly inside?)
      phase = 3u;
      x = x + CHANGING_BRACKET;
    } else if over > 1.0 && step >= 4.0 * CHANGING_CLOSE && x + over * step < select(span, min(span, far), cross_any) {
      phase = 4u;
      proved = step;
      x = x + over * step;
    } else {
      x = min(select(x + CHANGING_CLOSE, pr_on(x, step), step >= CHANGING_CLOSE), span);
    }
  }
  // (Left to the proving march.)
  changing_defer = true;
  return 2.0;
}
