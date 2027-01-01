const CROSS_THIN: f32 = 1e-4;
const CROSS_GRAIN: f32 = 1.0 / 1048576.0;
const CROSS_OVER: f32 = 1.6;
const CROSS_PROBE: f32 = 0.008;
// The bracket halves at least every other turn. Twenty halvings reach CROSS_GRAIN.
const CROSS_CLOSE_RUNS: u32 = 2u * 20u;
fn changing_units(steps: u32, points: u32) -> u32 {
  return (steps * points + 255u) / 256u;
}
// (One place runs the formula, whatever the march is doing: the GPU's
// compiler copies a function into every place that calls it, and each
// copy of every part's formula took code and registers from the whole walk.)
// A ray that only asks whether anything is there (the lamp's) sets this:
// a change of sign is its answer, with no closing in on it.
var<private> cross_any: bool = false;
// The browser's moving picture's eye ray (formula_march.wgsl `march_piece`,
// common.wgsl ROUND_FAST_CROSS) sets this: a crossing closed to 2 µm (still
// far finer than a pixel), a bolder first jump, and at most 512 runs, so one
// grazing ray never holds its wavefront. Unset (a resting picture's ray, a
// pick's, the lamp's, the window's, shapes.rs's), it is as before.
var<private> cross_fast: bool = false;
// A ghost's film (lit/sheets.wgsl `sheets_left`) sets this, a tenth of a pixel
// where it is: no step is shorter, nor a crossing closed finer. 0: as before.
// And its ray runs `cross_film_most` steps of formulas in all, then finds no more
// (`cross_spent`: past it once it has).
var<private> cross_film: f32 = 0.0;
var<private> cross_film_most: u32 = 0u;
var<private> cross_spent: u32 = 0u;
const CROSS_SAMPLE: u32 = 0u;
const CROSS_OVER_TRY: u32 = 1u;
const CROSS_PROBE_TRY: u32 = 2u;
const CROSS_CLOSE: u32 = 3u;
fn changing_cross(rec: u32, p: vec3f, md: vec3f, span: f32, entered: bool, far: f32) -> f32 {
  changing_unsure = false;
  cross_started_in = false;
  let r = rec;
  let k = geo_word(r + 1u) & 0x7fffffffu;
  let pieces = geo_word(r + 2u);
  let lip = bitcast<f32>(geo_word(r + 3u));
  let steps = changing_rec_steps(geo_word(r));
  let md_len = length(md);
  let bounded = lip > 0.0 && lip < 3.0e38;
  let reach = lip * md_len;
  var sphere_ok = bounded && reach > 0.0 && reach < 3.0e38 && span > 0.0;
  let stop = max(max(select(select(CROSS_THIN, 2e-3, cross_fast), 1e-3, cross_any), span * CROSS_GRAIN), cross_film);
  let probe = max(CROSS_PROBE, stop);
  let over_from = select(CROSS_OVER, 1.75, cross_fast);
  let max_runs = select(2048u, 512u, cross_fast);
  let limit = min(span, max(far, 0.0));
  // Lamp rays (`cross_any`) never sample past `limit` (e.g. a slice plane);
  // eye rays step to `span` and early-out via `limit` so concurrent `known`
  // updates from sibling boxes never alter step sizes or root brackets.
  let step_end = select(span, limit, cross_any);
  // Uniform-grid parameters used only when `!sphere_ok` (unbounded or extreme Lipschitz).
  let plain = span * md_len / CROSS_STEP;
  let finer = select(clamp(CROSS_FINE_STEPS / max(f32(steps) * plain, 1.0), 1.0, CROSS_FINER), 1.0, bounded || cross_any);
  let step = CROSS_STEP / finer;
  // Near a wall, let eye rays take steps as short as the probe. A
  // coarser minimum can skip a grazing edge even when the samples
  // are closing in on it. Keep room for the endpoint and closing in.
  let intervals = max(span * md_len / step, select(span / probe, 0.0, cross_any));
  let points = clamp(u32(ceil(intervals)) + 1u, 4u, min(1024u, max_runs - CROSS_CLOSE_RUNS - 1u));
  let min_step = max(span / f32(points - 1u), stop);
  var mode = CROSS_SAMPLE;
  var x = 0.0;      // where the formula is run next
  var q = 0u;       // sample index (0 = first eval; >0 = uniform index when !sphere_ok)
  var tp = 0.0;     // last proved point, and the formula value there
  var fp = 0.0;
  var over = over_from;
  var ahead_after = 0.0;
  var obs_reach = max(4.0 * md_len, 1e-6);
  var lo = 0.0;     // a change of sign, closing in
  var hi = 0.0;
  var flo = 0.0;
  var fhi = 0.0;
  var fa = 0.0;     // their weights (Illinois), and which end moved last
  var fb = 0.0;
  var side = 0;
  var halve = false;
  // (Paid for eight points at a time; a point of more than 256 units, one
  // at a time: eight of an interpreted wheel's 396,716 instructions are
  // more than a pixel's rays may do, draw.rs TOP.)
  let cost = changing_cost(steps, k);
  let each = select(8u, 1u, cost > 65536u);
  for (var runs = 0u; runs < max_runs; runs++) {
    if runs % each == 0u && !changing_pay(changing_units(cost, each)) {
      return -1.0;
    }
    if cross_film > 0.0 {
      cross_spent += steps;
      if cross_spent > cross_film_most {
        return 2.0;
      }
    }
    // (From the piece's start, `cross_a` along the box's ray from p: the
    // formula pass cuts a box's stretch in pieces, `cross_from`.)
    let f = changing_value(k, p + md * (cross_a + x), pieces);
    // What it says, and where the formula is run next.
    var advance = false;
    if mode == CROSS_SAMPLE {
      if q == 0u {
        if (entered || cross_any) && f < 0.0 {
          cross_started_in = true;
          return cross_found(0.0, span);
        }
        tp = 0.0;
        fp = f;
        advance = true;
      } else if (f < 0.0) != (fp < 0.0) {
        if cross_any {
          return cross_found(tp, span);
        }
        lo = tp; hi = x; flo = fp; fhi = f;
        mode = CROSS_CLOSE;
      } else {
        if sphere_ok {
          if abs(f) > abs(fp) * 1.05 {
            over = over_from;
          }
        } else {
          obs_reach = max(obs_reach, 2.0 * abs(f - fp) / max(x - tp, 1e-6));
        }
        tp = x;
        fp = f;
        advance = true;
      }
    } else if mode == CROSS_OVER_TRY {
      // Over-relaxed Lipschitz jump: verified empty iff the two spheres cover [tp, x].
      if (f < 0.0) == (fp < 0.0) && abs(fp) + abs(f) > reach * (x - tp) {
        tp = x;
        fp = f;
        mode = CROSS_SAMPLE;
        advance = true;
      } else if (f < 0.0) != (fp < 0.0) && cross_any {
        return cross_found(tp, span);
      } else {
        over = 1.0;
        mode = CROSS_SAMPLE;
        x = min(tp + max(0.98 * abs(fp) / reach, stop), step_end);
      }
    } else if mode == CROSS_PROBE_TRY {
      // Short lookahead probe near a surface to break Lipschitz Zeno stepping.
      if (f < 0.0) != (fp < 0.0) {
        if cross_any {
          return cross_found(tp, span);
        }
        lo = tp; hi = x; flo = fp; fhi = f;
        mode = CROSS_CLOSE;
      } else if abs(fp) + abs(f) > reach * (x - tp) {
        tp = x;
        fp = f;
        mode = CROSS_SAMPLE;
        advance = true;
      } else {
        // A loose box bound can spend every run near the entry, leaving
        // a wall unseen. Use the same sampler as for an unbounded box
        // from tp only if the observed slope would allow both the probe
        // and the sampler's minimum step from either end. Keep the fine
        // steps on a graze.
        obs_reach = max(obs_reach, 2.0 * abs(f - fp) / (x - tp));
        mode = CROSS_SAMPLE;
        if min(abs(fp), abs(f)) > obs_reach * max(probe, min_step) {
          sphere_ok = false;
          advance = true;
        } else {
          ahead_after = x;
          over = 1.0;
          x = min(tp + max(0.98 * abs(fp) / reach, stop), step_end);
        }
      }
    } else {
      if f == 0.0 {
        return cross_found(x, span);
      }
      let width = hi - lo;
      if (f < 0.0) == (flo < 0.0) {
        lo = x; flo = f; fa = f;
        if side == -1 { fb *= 0.5; }
        side = -1;
      } else {
        hi = x; fhi = f; fb = f;
        if side == 1 { fa *= 0.5; }
        side = 1;
      }
      halve = !halve && hi - lo > 0.5 * width;
    }
    if mode == CROSS_SAMPLE && advance {
      if sphere_ok {
        let r0 = abs(fp) / reach;
        if tp >= limit || tp + r0 * 0.999 >= limit {
          return 2.0;
        }
        q = 1u;
        if r0 < probe && tp >= ahead_after && tp + probe <= step_end {
          mode = CROSS_PROBE_TRY;
          x = tp + probe;
        } else if over > 1.0 && r0 >= 4.0 * stop {
          mode = CROSS_OVER_TRY;
          x = min(tp + over * r0, step_end);
        } else {
          x = min(tp + max(r0 * 0.98, stop), step_end);
        }
      } else {
        if tp >= limit {
          return 2.0;
        }
        if q == 0u {
          // Take one fine step first so `obs_reach` measures the local slope before jumping.
          q = 1u;
          x = min(tp + min_step, step_end);
        } else {
          let cap_step = select(0.35, 0.5, cross_any) / max(md_len, 1e-6);
          let jump = clamp(abs(fp) / obs_reach, min_step, max(cap_step, min_step));
          x = min(tp + jump, step_end);
        }
      }
    }
    if mode == CROSS_CLOSE {
      if lo >= far {
        return 2.0;
      }
      if cross_any {
        // The far sample may be exactly at the cut, with a crossing
        // strictly before it. As in the proving march, keep the bracket's
        // start for a ray that only asks whether it was stopped.
        return cross_found(lo, span);
      }
      let width = hi - lo;
      if width <= stop {
        break;
      }
      if side == 0 {
        fa = flo;
        fb = fhi;
      }
      x = lo + 0.5 * width;
      if !halve {
        x = clamp(lo + width * abs(fa) / max(abs(fa) + abs(fb), 1e-30), lo + 0.01 * width, hi - 0.01 * width);
      }
    }
  }
  if mode != CROSS_CLOSE {
    changing_unsure = true;
    return 2.0;
  }
  return cross_found(lo + (hi - lo) * abs(flo) / max(abs(flo) + abs(fhi), 1e-30), span);
}
