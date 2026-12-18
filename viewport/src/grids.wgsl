// A sampled grid's reading (grids.rs): `grid_value` plain (the sampling
// march's, normals'), `grid_range` an interval holding the kernel's
// component over a box (the proving marches'), `grid_dq` its change along
// a way. The bound code is made of PRELUDE's primitives only: the cell
// coordinate (q - o) / h worked out on intervals (the descriptor holds the
// singles either side of the kernel's origin and spacing), clamped into the
// grid as the kernel clamps it, and per cell the box meets the lerps on
// intervals of the samples (exact singles), divided by the spacing once per
// differentiated axis. A flush or rounding anywhere is in the interval it
// happened in, carried through the division: round seven of the review,
// finding 1 (a difference of two samples flushed to 0, then divided by a
// spacing of 1e-6, drew a surface 0.735 mm off, sure).
fn grid_sample(at: u32, n: vec3u, i: vec3u) -> f32 {
  return bitcast<f32>(geo_word(at + (i.z * n.y + i.y) * n.x + i.x));
}
fn grid_value(id: u32, mask: u32, q: vec3f) -> f32 {
  let b = grids_at() + GRID_DESC * id;
  let o = vec3f(bitcast<f32>(geo_word(b)), bitcast<f32>(geo_word(b + 1u)), bitcast<f32>(geo_word(b + 2u)));
  // The lower endpoint doubles as the sentinel for unreadable bounds.
  let h = bitcast<f32>(geo_word(b + 11u));
  let n = vec3u(geo_word(b + 4u), geo_word(b + 5u), geo_word(b + 6u));
  let at = geo_word(b + 7u);
  let u = clamp((q - o) / h, vec3f(0.0), vec3f(n - 1u));
  let i = min(vec3u(floor(u)), max(n, vec3u(2u)) - 2u);
  let t = u - vec3f(i);
  let j = min(i + 1u, n - 1u);
  let d = vec3<bool>((mask & 1u) != 0u, (mask & 2u) != 0u, (mask & 4u) != 0u);
  let x00 = grid_lerp(grid_sample(at, n, i), grid_sample(at, n, vec3u(j.x, i.y, i.z)), t.x, d.x);
  let x10 = grid_lerp(grid_sample(at, n, vec3u(i.x, j.y, i.z)), grid_sample(at, n, vec3u(j.x, j.y, i.z)), t.x, d.x);
  let x01 = grid_lerp(grid_sample(at, n, vec3u(i.x, i.y, j.z)), grid_sample(at, n, vec3u(j.x, i.y, j.z)), t.x, d.x);
  let x11 = grid_lerp(grid_sample(at, n, vec3u(i.x, j.y, j.z)), grid_sample(at, n, j), t.x, d.x);
  var r = grid_lerp(grid_lerp(x00, x10, t.y, d.y), grid_lerp(x01, x11, t.y, d.y), t.z, d.z);
  for (var k = 0u; k < countOneBits(mask); k++) {
    r = r / h;
  }
  return r;
}
// a + (b - a) t, or b - a along a differentiated axis (plain).
fn grid_lerp(a: f32, b: f32, t: f32, diff: bool) -> f32 {
  let d = b - a;
  return select(a + d * t, d, diff);
}

// ---- Bound code (PRELUDE's primitives only) ----
// The grid's origin along each axis and spacing as intervals holding the
// kernel's doubles (grids.rs `words`); a spacing whose low end is 0 marks
// a grid whose samples are not all finite singles within IV_BIG: unknown.
fn grid_o(b: u32, k: u32) -> vec2f {
  return iv_coord(bitcast<f32>(geo_word(b + k)), bitcast<f32>(geo_word(b + 8u + k)));
}
fn grid_h(b: u32) -> vec2f {
  return iv_coord(bitcast<f32>(geo_word(b + 3u)), bitcast<f32>(geo_word(b + 11u)));
}
// A grid index as a single, exactly: every index of a grid the bounds read
// is at most 2^24 (grids.rs MOST_POINTS: a grid with an axis longer is
// unsound, its spacing word 0, and no bound reads it), and every whole
// number to 2^24 is a single (round eight, finding 3: f32(16777217u)
// rounded to 16777216).
fn grid_index(i: u32) -> f32 {
  return f32(i);
}
// The cell coordinate along an axis of a coordinate's interval a, clamped
// into the grid's [0, n - 1] as the kernel clamps it.
fn grid_u(a: vec2f, o: vec2f, h: vec2f, n: u32) -> vec2f {
  let u = iv_div(iv_sub(a, o), h);
  return iv_min(iv_max(u, vec2f(0.0)), iv_exact(grid_index(n - 1u)));
}
// The cells an axis's coordinate interval meets (the kernel's cell of u is
// min(floor(u), n - 2)): first and last.
fn grid_cells(u: vec2f, n: u32) -> vec2u {
  let f = iv_floor(u);
  let last = max(n, 2u) - 2u;
  return vec2u(min(u32(f.x), last), min(u32(f.y), last));
}
// u's part in cell c, less c: t in [0, 1].
fn grid_t(u: vec2f, c: u32) -> vec2f {
  let cc = iv_exact(grid_index(c));
  return iv_meet(iv_sub(iv_meet(u, iv_hull(cc, iv_add(cc, vec2f(1.0)))), cc), vec2f(0.0, 1.0));
}
fn grid_s(at: u32, n: vec3u, i: vec3u) -> vec2f {
  return iv_exact(grid_sample(at, n, i));
}
// a + (b - a) t on intervals, or b - a along a differentiated axis.
fn grid_ilerp(a: vec2f, b: vec2f, t: vec2f, diff: bool) -> vec2f {
  let d = iv_sub(b, a);
  return select(iv_add(a, iv_mul(d, t)), d, diff);
}
// Component `mask` over the box ax x ay x az (`_range`'s grid step): the
// hull over the cells it meets (at most 64, else all it can be) of the
// cell's interpolant over the box's part in it, divided by the spacing
// once per differentiated axis.
fn grid_range(id: u32, mask: u32, ax: vec2f, ay: vec2f, az: vec2f) -> vec2f {
  let b = grids_at() + GRID_DESC * id;
  let h = grid_h(b);
  if !(h.x > 0.0) || !iv_known(ax) || !iv_known(ay) || !iv_known(az) {
    return iv_all();
  }
  let n = vec3u(geo_word(b + 4u), geo_word(b + 5u), geo_word(b + 6u));
  let at = geo_word(b + 7u);
  let ux = grid_u(ax, grid_o(b, 0u), h, n.x);
  let uy = grid_u(ay, grid_o(b, 1u), h, n.y);
  let uz = grid_u(az, grid_o(b, 2u), h, n.z);
  let cx = grid_cells(ux, n.x);
  let cy = grid_cells(uy, n.y);
  let cz = grid_cells(uz, n.z);
  // (Each axis's count first: their product could wrap past 2^32.)
  if cx.y - cx.x >= 64u || cy.y - cy.x >= 64u || cz.y - cz.x >= 64u || (cx.y - cx.x + 1u) * (cy.y - cy.x + 1u) * (cz.y - cz.x + 1u) > 64u {
    return iv_all();
  }
  let d = vec3<bool>((mask & 1u) != 0u, (mask & 2u) != 0u, (mask & 4u) != 0u);
  var r = vec2f(IV_INF, IV_NEG_INF);
  for (var kz = cz.x; kz <= cz.y; kz++) {
    for (var ky = cy.x; ky <= cy.y; ky++) {
      for (var kx = cx.x; kx <= cx.y; kx++) {
        let i = vec3u(kx, ky, kz);
        let j = min(i + 1u, n - 1u);
        let tx = grid_t(ux, kx);
        let ty = grid_t(uy, ky);
        let tz = grid_t(uz, kz);
        let x00 = grid_ilerp(grid_s(at, n, i), grid_s(at, n, vec3u(j.x, i.y, i.z)), tx, d.x);
        let x10 = grid_ilerp(grid_s(at, n, vec3u(i.x, j.y, i.z)), grid_s(at, n, vec3u(j.x, j.y, i.z)), tx, d.x);
        let x01 = grid_ilerp(grid_s(at, n, vec3u(i.x, i.y, j.z)), grid_s(at, n, vec3u(j.x, i.y, j.z)), tx, d.x);
        let x11 = grid_ilerp(grid_s(at, n, vec3u(i.x, j.y, j.z)), grid_s(at, n, j), tx, d.x);
        let v = grid_ilerp(grid_ilerp(x00, x10, ty, d.y), grid_ilerp(x01, x11, ty, d.y), tz, d.z);
        r = iv_hull(r, v);
      }
    }
  }
  for (var k = 0u; k < countOneBits(mask); k++) {
    r = iv_div(r, h);
  }
  return r;
}
// The range of the change of component `mask` along a way whose
// coordinates change by qx, qy, qz over the box ax x ay x az (`_drange`'s
// chain rule): per axis it is not differentiated along, the range of its
// derivative there (0 among it where the box leaves the grid along that
// axis: the component reads the point clamped into the grid) times that
// coordinate's change. All it can be where the component is differentiated
// along an axis the box crosses a cell's face along (it jumps there).
fn grid_dq(id: u32, mask: u32, ax: vec2f, ay: vec2f, az: vec2f, qx: vec2f, qy: vec2f, qz: vec2f) -> vec2f {
  let b = grids_at() + GRID_DESC * id;
  let h = grid_h(b);
  if !(h.x > 0.0) || !iv_known(ax) || !iv_known(ay) || !iv_known(az) {
    return iv_all();
  }
  let n = vec3u(geo_word(b + 4u), geo_word(b + 5u), geo_word(b + 6u));
  let a3 = array<vec2f, 3>(ax, ay, az);
  let qs = array<vec2f, 3>(qx, qy, qz);
  var r = vec2f(0.0);
  for (var k = 0u; k < 3u; k++) {
    let nk = n[k];
    let u = iv_div(iv_sub(a3[k], grid_o(b, k)), h);
    let top = iv_exact(grid_index(nk - 1u));
    let c = grid_cells(iv_min(iv_max(u, vec2f(0.0)), top), nk);
    if (mask & (1u << k)) != 0u {
      if c.x != c.y {
        return iv_all();
      }
      continue;
    }
    let q = qs[k];
    if iv_zero(q) {
      continue;
    }
    var dk = grid_range(id, mask | (1u << k), ax, ay, az);
    // (Outside the grid along k, or possibly: 0 there.)
    if u.x < 0.0 || u.y > top.x {
      dk = iv_hull(dk, vec2f(0.0));
    }
    r = iv_add(r, iv_mul(dk, q));
  }
  return r;
}
