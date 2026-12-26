// The march of the boxes the walk left waiting (formula_walk.wgsl), in
// passes of their own: their shader holds the formulas and the march
// (shapes.rs `changing_cross`) and nothing of the walk, so it is small and
// every thread of a group marches. Each box's stretch is cut in pieces
// (as many as leave F_THREADS threads busy, at most F_MOST: one where the
// GPU is full, many where only a few rays are left), each marched by a
// thread of its own as a box is, and each box's answer is the first of
// its pieces': its first crossing, and the nearest a piece was left
// unsure. F_STAGE (put in front by lit/mod.rs): 0 the march of the
// round's boxes, whose pieces the quick march leaves go on the proving
// march's list; 1 that proving march, each piece cut again. F_GROUP (put
// in front too): in a stage-0 march of several groups' shaders binned by
// group (formula_walk.wgsl `fbin_scatter`), this shader's group, whose
// boxes alone it is given; else 0xffffffff, every box offered. Then
// `fsettle` settles each pixel from its boxes' answers, or puts it back.
//
// A piece is marched as a box whose ray comes in from outside (a crossing
// at its start is the crossing there: what the march of the whole box
// finds there too). A box whose ray starts in material and looks for where
// it leaves it (not `entered`, an eye's ray) is not cut.

// What settling a pixel costs beside its formula, in units (reading the
// boxes, the slope at a hit, the marks): paid before, as all work is.
const F_SETTLE: u32 = 16u;

// The pixel a thread marches for (what WFH_FORMULA_TRACE follows).
var<private> pix: u32;

// The march's pay (shapes.rs `changing_cross`): the ray's work, more from
// the pool when that runs out, as a walk's ray climbs its ladder.
fn changing_pay(n: u32) -> bool {
  while !spend(n) {
    if !more_work() {
      return false;
    }
  }
  return true;
}

// The ray's direction in a box's body, a millimetre of it (as the walk
// works it out: the matrices' rows in pairs, shader.wgsl `instance`).
fn f_md(ii: u32, d: vec3f) -> vec3f {
  let I = &insts[ii];
  zero = bitcast<u32>(I.anchor.w);
  let dir = map_ray(ii, d);
  return vec3f(dir[0].x, dir[1].x, dir[2].x) * I.unit.xyz;
}
// The ray's direction: the eye's through the pixel, or the lamp's.
fn f_dir(slot: u32, lamp: bool) -> vec3f {
  if lamp {
    return lit.sun.xyz;
  }
  let i = pixel_at(slot);
  return pixel_dir(vec2u(i % cam.width, i / cam.width));
}

fn f_cut(d: vec3f, lamp: bool) -> f32 {
  if lamp {
    return 0.0;
  }
  return slice_span(pixel_origin, d).x;
}

@compute @workgroup_size(64)
fn fmarch(@builtin(global_invocation_id) gid: vec3u, @builtin(local_invocation_index) lane: u32, @builtin(workgroup_id) wg: vec3u, @builtin(num_workgroups) nw: vec3u) {
  _ = lay.prg_len;
  let wg_idx = wg.x + nw.x * wg.y;
  begin_group(lane, wg_idx);
  let t0 = wg_idx * 64u + lane;
  f_spill_tid = t0;
  let stride = group_stride(64u, nw);
  if F_STAGE == 0u && F_GROUP != 0xffffffffu {
    // A thread a piece of a box of this shader's group alone (fbin, laid out
    // by formula_walk.wgsl `fbin_scatter`): box-innermost, as below.
    let cnt = atomicLoad(&fatom[F_GCNT + F_GROUP]);
    if cnt > 0u {
      let m = max(atomicLoad(&fatom[F_M1]), 1u);
      let total = cnt * m;
      let goff = atomicLoad(&fatom[F_GOFF + F_GROUP]);
      for (var t = t0; t < total; t += stride) {
        let k = fmem[flay.bin_at + goff + t % cnt];
        let slot = fmem[fbox_at(k) + 7u];
        march_piece(slot, fjob_load(slot), k, t / cnt, m, 0u, 1u, 0.0);
      }
    }
  } else if F_STAGE == 0u {
    // Pixel-innermost mapping: wave 0 runs box 0 / piece 0 for every parked pixel
    // (100% active lanes, coherent adjacent pixels), so later pieces and boxes see
    // hits written to `fatom` and early-out before calling `changing_cross`.
    let parked = atomicLoad(&fatom[F_PARKED]);
    if parked > 0u {
      let m = max(atomicLoad(&fatom[F_M1]), 1u);
      let fk = max(atomicLoad(&fatom[F_K]), 1u);
      let total = parked * m * fk;
      for (var t = t0; t < total; t += stride) {
        let si = t % parked;
        let rem = t / parked;
        let piece = rem % m;
        let kk = rem / m;
        let slot = fmem[flist_at(2u * fcap() + si)];
        let j = fjob_load(slot);
        if kk < fjob_n_of(j.packed) {
          march_piece(slot, j, fjob_base_of(j.packed) + kk, piece, m, 0u, 1u, 0.0);
        }
      }
    }
  } else {
    // A thread a part of a piece the quick march left (piece-innermost so part 0
    // runs across all deferred pieces before later parts launch).
    let n = min(atomicLoad(&fatom[F_PROOF]), f_room());
    if n > 0u {
      let m = max(atomicLoad(&fatom[F_M2]), 1u);
      let total = n * m;
      let m1 = atomicLoad(&fatom[F_M1]);
      for (var t = t0; t < total; t += stride) {
        let k = t % n;
        let part = t / n;
        let e = fmem[flist_at(f_left() + 2u * k)];
        let done = bitcast<f32>(fmem[flist_at(f_left() + 2u * k + 1u)]);
        let slot = fmem[fbox_at(e >> 6u) + 7u];
        march_piece(slot, fjob_load(slot), e >> 6u, e & 63u, m1, part, m, done);
      }
    }
  }
  end_group();
}

// Piece `part` of `parts` of piece `piece` of `pieces` of box `k` (in
// fbox) of `slot`. False where nothing past it is wanted (a crossing
// found or known before it, or refused).
// (`done`: of piece `piece`, what the quick march proved before is passed.)
fn march_piece(slot: u32, j: FJob, k: u32, piece: u32, pieces: u32, part: u32, parts: u32, done: f32) -> bool {
  let b = fbox_at(k);
  let r = fres_at(4u * k);
  let lamp = (fjob_flags_of(j.packed) & F_LAMP) != 0u;
  let jn = fjob_n_of(j.packed);
  let jbase = fjob_base_of(j.packed);
  let rec = fmem[b + 6u];
  let entered = (rec >> 31u) != 0u;
  let cut = entered || lamp;
  if !cut && (piece > 0u || part > 0u) {
    return true; // (not cut: the first piece is the whole box)
  }
  let tin = bitcast<f32>(fmem[b + 4u]);
  let far = j.best - tin;
  let cap = (rec & F_CAP) != 0u && !lamp;
  if cap && far <= 0.0 && (piece > 0u || part > 0u) {
    return false;
  }
  // (A box of a formula another group's shader marches: not this one's.
  // shapes.rs `Moving::groups`. A binned march is given its own alone.)
  if F_GROUP == 0xffffffffu && !changing_mine(geo_word((rec & F_REC) + 1u) & 0x7fffffffu) {
    return true;
  }
  // Fast shadow early-out before computing ray direction / box slices: any box
  // of this pixel that already found an occluder settles the shadow ray.
  if lamp {
    for (var q = 0u; q < jn; q++) {
      if bitcast<f32>(atomicLoad(&fatom[fres_at(4u * (jbase + q))])) < 3.4e38 {
        return false;
      }
    }
  }
  let extent = bitcast<f32>(fmem[b + 3u]);
  let span = select(min(extent, max(far, 0.0)), extent, cap);
  let ii = fmem[b + 5u];
  // (The piece of the box: [a0, e0]; its part: [a, e].)
  let np = select(1u, pieces, cut);
  let ip = select(0u, piece, cut);
  let a0 = span * f32(ip) / f32(np) + done;
  let e0 = select(span, span * f32(ip + 1u) / f32(np), ip + 1u < np);
  let nq = select(1u, parts, cut);
  let iq = select(0u, part, cut);
  let a = select(a0, a0 + (e0 - a0) * f32(iq) / f32(nq), iq > 0u);
  let e = select(e0, a0 + (e0 - a0) * f32(iq + 1u) / f32(nq), iq + 1u < nq);
  let at = u32(a > 0.0);
  // A proved cap hits at the cut. At equal depth, settle keeps the walk's
  // hit first, then the first box in this batch.
  let d = f_dir(slot, lamp);
  let at_cut = f_cut(d, lamp);
  var known = j.best;
  var known_box = 0u;
  var known_cap = false;
  if !lamp {
    for (var q = 0u; q < jn; q++) {
      let qb = fbox_at(jbase + q);
      let qr = fres_at(4u * (jbase + q));
      let c = bitcast<f32>(atomicLoad(&fatom[qr]));
      if c < 3.4e38 {
        let capped = (fmem[qb + 6u] & F_CAP) != 0u && (atomicLoad(&fatom[qr + 2u]) & F_STARTED_IN) != 0u;
        let hit = select(bitcast<f32>(fmem[qb + 4u]) + c, at_cut, capped);
        if hit < known {
          known = hit;
          known_box = q + 1u;
          known_cap = capped;
        }
      }
    }
  }
  let starts_cap = cap && a == 0.0;
  let earliest = select(tin + a, at_cut, starts_cap);
  let own_box = k - jbase + 1u;
  let wins_tie = ((starts_cap || known_cap) && known_box > own_box) || (starts_cap && known_box == own_box && !known_cap);
  if earliest >= known && !(earliest == known && wins_tie) {
    return false;
  }
  let wall_can_win = tin < known || (tin == known && known_box > own_box);
  let known_far = min(far, known - tin);
  // Keep the piece's own span fixed so concurrent hits from sibling boxes only
  // early-out via `search` without shifting sample steps or brackets.
  let e_eff = e;
  let search = select(known_far - a, 0.0, starts_cap && !wall_can_win);
  begin_work();
  pix = pixel_at(slot);
  cross_any = lamp;
  // (Coarser crossings for a moving picture's eye alone, and only a ray come
  // into the box from outside: one that starts in material looks for where it
  // leaves it, past walls as thin as a belt's, and steps as a resting one's.)
  cross_fast = !lamp && entered && (round.spare.x & ROUND_FAST_CROSS) != 0u;
  let md = f_md(ii, d);
  let p = vec3f(bitcast<f32>(fmem[b]), bitcast<f32>(fmem[b + 1u]), bitcast<f32>(fmem[b + 2u]));
  cross_from(p, a);
  changing_unsure = false;
  changing_defer = false;
  cross_band = -1.0;
  quick_done = 0.0;
  var s = -1.0;
  if changing_pay(F_SETTLE) {
    s = changing_cross(rec & F_REC, p, md, e_eff - a, entered || at > 0u, search);
  }
  if s < 0.0 || ran_out() {
    atomicOr(&fatom[r + 2u], F_REFUSED);
    count_work();
    return false;
  }
  count_work();
  if changing_defer {
    let q = atomicAdd(&fatom[F_PROOF], 1u);
    atomicAdd(&left[14], 1u);
    if q >= f_room() {
      atomicOr(&fatom[r + 2u], F_REFUSED);
      return false;
    }
    fmem[flist_at(f_left() + 2u * q)] = (k << 6u) | piece;
    fmem[flist_at(f_left() + 2u * q + 1u)] = bitcast<u32>(quick_done);
    return true;
  }
  if changing_unsure {
    atomicMin(&fatom[r + 1u], bitcast<u32>(a));
  }
  if cross_band >= 0.0 {
    atomicMin(&fatom[r + 3u], bitcast<u32>(a + cross_band));
  }
  if s <= 1.0 {
    if cap && a == 0.0 && cross_started_in && cross_hit == 0.0 {
      atomicOr(&fatom[r + 2u], F_STARTED_IN);
    }
    atomicMin(&fatom[r], bitcast<u32>(a + cross_hit));
    return false;
  }
  return true;
}

// A thread a waiting slot: its boxes' answers settle the pixel, or put it
// back for the next round's walk.
@compute @workgroup_size(64)
fn fsettle(@builtin(global_invocation_id) gid: vec3u, @builtin(local_invocation_index) lane: u32, @builtin(workgroup_id) wg: vec3u, @builtin(num_workgroups) nw: vec3u) {
  let wg_idx = wg.x + nw.x * wg.y;
  begin_group(lane, wg_idx);
  let parked = atomicLoad(&fatom[F_PARKED]);
  let stride = group_stride(64u, nw);
  for (var t = wg_idx * 64u + lane; t < parked; t += stride) {
    settle(fmem[flist_at(2u * fcap() + t)]);
  }
  end_group();
}

fn settle(slot: u32) {
  fslot = slot;
  let j = fjob_load(slot);
  let i = pixel_at(slot);
  let lamp = (fjob_flags_of(j.packed) & F_LAMP) != 0u;
  let jn = fjob_n_of(j.packed);
  let jbase = fjob_base_of(j.packed);
  let at_cut = f_cut(f_dir(slot, lamp), lamp);
  begin_work();
  pix = i;
  var hit = 1e30;
  var win = 0u;
  var cap = false;
  var unsure = j.unsure;
  band_from = j.band;
  var refused = !changing_pay(F_SETTLE);
  // The nearest a box whose march was refused could hit. Its refusal leaves
  // the pixel unfinished only where that is not past the nearest hit found:
  // whether a box beyond it marched before a nearer box's hit stopped it
  // (march_piece's `known`) is down to the GPU's order, the answer is not.
  var refused_from = 1e30;
  var refused_by = 0u;
  var m = FKey(-3.4e38, -3.4e38, 0u, 0u);
  for (var k = 0u; k < jn; k++) {
    let b = fbox_at(jbase + k);
    let r = fres_at(4u * (jbase + k));
    let tin = bitcast<f32>(fmem[b + 4u]);
    let c = bitcast<f32>(atomicLoad(&fatom[r]));
    let u = bitcast<f32>(atomicLoad(&fatom[r + 1u]));
    let answer = atomicLoad(&fatom[r + 2u]);
    if (answer & F_REFUSED) != 0u {
      // (A cap can hit at the cut, before its box entry.)
      let earliest = select(tin, min(tin, at_cut), (fmem[b + 6u] & F_CAP) != 0u && !lamp);
      if earliest < refused_from {
        refused_from = earliest;
        refused_by = F_WAITS | fmem[b + 5u];
      }
    }
    if c < 3.4e38 && (fmem[b + 6u] & F_CAP) != 0u && (answer & F_STARTED_IN) != 0u && !lamp {
      if u <= 0.0 {
        unsure = min(unsure, at_cut);
      }
      if at_cut < hit {
        hit = at_cut;
        win = k;
        cap = true;
      }
    } else if c < 3.4e38 && tin + c < hit {
      hit = tin + c;
      win = k;
      cap = false;
    }
    if u < 3.4e38 {
      unsure = min(unsure, tin + u);
    }
    let bd = bitcast<f32>(atomicLoad(&fatom[r + 3u]));
    if bd < 3.4e38 {
      band_from = min(band_from, tin + bd);
    }
    // Only a box left before the walk's hit can send this ray back for
    // another round. Otherwise put_back will never need the resume key.
    if !(j.q >= j.best) {
      let key = fbox_key(b, at_cut);
      if fkey_before(m, key) {
        m = key;
      }
    }
  }
  // (A lamp's ray asks whether anything is there: any crossing answers it.)
  refused = refused || (refused_from < 1e30 && select(refused_from <= min(hit, j.best), !(hit < j.best), lamp));
  if !refused && !lamp && hit < j.best && !cap {
    let wb = fbox_at(jbase + win);
    let wrec = fmem[wb + 6u] & F_REC;
    let units = changing_units(changing_cost(changing_rec_steps(geo_word(wrec)), geo_word(wrec + 1u) & 0x7fffffffu), CHANGING_SLOPE_COST);
    refused = !changing_pay(units);
  }
  if refused {
    halt = RAN_OUT;
    end_work(i);
    if lamp {
      // (A moving quad's ray: its pixels stay lit, as `lamp_quad` left them.)
      if fjob_quad(slot) == 0u {
        gbuf[i].flags |= UNFINISHED;
        if !BOUNDED {
          gbuf[i].look = refused_by;
        }
      }
    } else {
      gbuf[i] = G(1e30, 0.0, 0.0, 1.0, -1, refused_by, UNFINISHED, 0u);
    }
    return;
  }
  end_work(i);
  if lamp {
    unsure_from = unsure;
    if hit < j.best || j.q >= j.best {
      band_unsure(select(1e30, hit, hit < j.best), true);
      unsure = unsure_from;
    }
    if hit < j.best {
      let u = unsure < 1e30 && unsure <= hit;
      fsun_put(slot, i, select(0u, 3u, u));
      if u {
        atomicAdd(&left[12], 1u);
      }
    } else if j.q >= j.best {
      let u = unsure < 1e30;
      fsun_put(slot, i, select(1u, 4u, u));
      if u {
        atomicAdd(&left[12], 1u);
      }
    } else {
      put_back(slot, unsure, m);
    }
    return;
  }
  if hit < j.best && !cap {
    let wb = fbox_at(jbase + win);
    let dd = depth_of(bitcast<f32>(fmem[wb + 4u]), bitcast<f32>(atomicLoad(&fatom[fres_at(4u * (jbase + win))])));
    hit = dd.x;
    if dd.y > DEPTH_ROUNDING {
      unsure = min(unsure, hit);
    }
  }
  if hit < j.best {
    let b = fbox_at(jbase + win);
    let ii = fmem[b + 5u];
    let d = f_dir(slot, false);
    if cap {
      gbuf[i] = G(hit, -lit.slice.x, -lit.slice.y, -lit.slice.z, i32(ii), irec_at(ii).y, 0u, gbuf[i].sun);
    } else {
      gbuf[i] = G(hit, -d.x, -d.y, -d.z, i32(ii), irec_at(ii).y, 0u, gbuf[i].sun);
      fjob_set_flags(slot, fjob_flags(slot) | F_NORMAL);
    }
    fjob_set_n(slot, win);
  } else {
    hit = j.best;
  }
  if hit <= j.q {
    unsure_from = unsure;
    band_unsure(hit, false);
    settle_eye(i, hit, unsure_from, j);
  } else {
    put_back(slot, unsure, m);
  }
}

const F_NORMAL: u32 = 16u;
@compute @workgroup_size(16)
fn fnormal(@builtin(workgroup_id) wg: vec3u, @builtin(local_invocation_index) lane: u32, @builtin(num_workgroups) nw: vec3u) {
  _ = lay.prg_len;
  let wg_idx = wg.x + nw.x * wg.y;
  f_lane = lane;
  f_spill_tid = wg_idx * 16u + lane;
  let parked = atomicLoad(&fatom[F_PARKED]);
  let stride = group_stride(64u, nw);
  for (var base = 64u * wg_idx; base < parked; base += stride) {
    for (var sub = 0u; sub < 4u; sub++) {
      let t = base + sub * 16u + lane;
      if t < parked {
        fnormal_one(t);
      }
    }
  }
}

fn fnormal_one(t: u32) {
  let slot = fmem[flist_at(2u * fcap() + t)];
  let j = fjob_load(slot);
  let fl = fjob_flags_of(j.packed);
  if (fl & F_NORMAL) == 0u {
    return;
  }
  let b = fbox_at(fjob_base_of(j.packed) + fjob_n_of(j.packed));
  let rec = fmem[b + 6u] & F_REC;
  let k = geo_word(rec + 1u) & 0x7fffffffu;
  if !changing_mine(k) {
    return;
  }
  fjob_set_flags(slot, fl & ~F_NORMAL);
  let i = pixel_at(slot);
  let ii = fmem[b + 5u];
  let d = f_dir(slot, false);
  let md = f_md(ii, d);
  let tin = bitcast<f32>(fmem[b + 4u]);
  let at = vec3f(bitcast<f32>(fmem[b]), bitcast<f32>(fmem[b + 1u]), bitcast<f32>(fmem[b + 2u])) + md * (gbuf[i].t - tin);
  let I = &insts[ii];
  let g = changing_slope(k, at, geo_word(rec + 2u)).yzw * I.unit.xyz;
  var n = I.m0.xyz * g.x + I.m1.xyz * g.y + I.m2.xyz * g.z;
  let len = length(n);
  if len > 0.0 {
    n = n / len;
  } else {
    n = -d;
  }
  gbuf[i].nx = n.x;
  gbuf[i].ny = n.y;
  gbuf[i].nz = n.z;
}

fn settle_eye(i: u32, hit: f32, unsure: f32, j: FJob) {
  let d = pixel_dir(vec2u(i % cam.width, i / cam.width));
  var flags = 0u;
  let behind = min(hit, floor_t(d));
  if j.near < behind + 2e-3 + held(min(behind, 1e20)) {
    flags |= 1u;
  }
  if unsure < 1e30 && (hit >= 1e30 || unsure <= hit) {
    flags |= UNSURE;
    atomicAdd(&left[11], 1u);
  }
  gbuf[i].flags = flags;
}

fn put_back(slot: u32, unsure: f32, m: FKey) {
  let jb = fjob_base(slot);
  fmem[jb + 1u] = bitcast<u32>(unsure);
  fmem[jb + 8u] = bitcast<u32>(band_from);
  let old_p = fmem[jb + 4u];
  let fl = (fjob_flags_of(old_p) & ~F_MARCHED_CAP) | F_MARCHED | select(0u, F_MARCHED_CAP, (m.rec & F_CAP) != 0u);
  fmem[jb + 4u] = (old_p & ~F_FLAGS_MASK) | fl;
  fmem[jb + 5u] = bitcast<u32>(m.tin);
  fmem[jb + 6u] = m.inst;
  fmem[jb + 7u] = m.rec & F_REC;
  let next = 1u - (atomicLoad(&fatom[F_CUR]) & 1u);
  let n = atomicAdd(&fatom[F_N + next], 1u);
  fmem[flist_at(next * fcap() + n)] = slot;
}

