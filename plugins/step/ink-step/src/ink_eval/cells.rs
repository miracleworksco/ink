//! Nearest-cell repetition: a coordinate stepped by whole cells along its own axis
//! (`(- x e (* p (clamp (floor (+ .5 (/ (- x e) p))) 0 n)))`, a rail's bolt holes), and `warp`
//! of a feature read at it, built as one copy per cell.

use super::*;

/// `lin + k · clamp(floor(a · p[axis] + c), lo, hi)`: a coordinate stepped by whole cells along
/// one axis, as nearest-cell repetition writes it (`(- x e (* p (clamp (floor ...) 0 n))))`, a
/// rail's bolt holes). `warp` builds a feature read at it as one copy per cell.
#[derive(Clone, Debug, PartialEq)]
pub struct Stepped {
    pub lin: LinearExpr,
    pub k: f64,
    pub axis: usize,
    pub a: f64,
    pub c: f64,
    pub lo: f64,
    pub hi: f64,
}

impl Stepped {
    /// `floor(l)` of a linear field along one axis.
    pub(super) fn floor(l: &LinearExpr) -> Option<Stepped> {
        let along: Vec<usize> = (0..3).filter(|&j| l.a[j] != 0.0).collect();
        let [axis] = along.as_slice() else { return None };
        Some(Stepped { lin: LinearExpr { a: [0.0; 3], c: 0.0 }, k: 1.0, axis: *axis, a: l.a[*axis], c: l.c, lo: f64::NEG_INFINITY, hi: f64::INFINITY })
    }

    /// `self + s · l` (a linear field or number).
    pub(super) fn plus(mut self, l: &LinearExpr, s: f64) -> Val {
        for j in 0..3 {
            self.lin.a[j] += s * l.a[j];
        }
        self.lin.c += s * l.c;
        Val::Stepped(self)
    }

    pub(super) fn scaled(mut self, s: f64) -> Val {
        self.lin = LinearExpr { a: self.lin.a.map(|v| v * s), c: self.lin.c * s };
        self.k *= s;
        Val::Stepped(self)
    }

    /// The cells: each step value `i` with the interval of `p[axis]` where the floor is `i`
    /// (the end cells running on to infinity). `None` unless clamped to whole numbers, at most
    /// `MAX_CELLS` of them.
    pub fn cells(&self) -> Option<Vec<(f64, f64, f64)>> {
        const MAX_CELLS: f64 = 4096.0;
        if !(self.lo.is_finite() && self.hi.is_finite() && self.lo.fract() == 0.0 && self.hi.fract() == 0.0 && self.lo <= self.hi && self.a != 0.0) {
            return None;
        }
        if self.hi - self.lo >= MAX_CELLS {
            return None;
        }
        // floor(a t + c) = i where i <= a t + c < i + 1.
        let at = |u: f64| (u - self.c) / self.a;
        let n = (self.hi - self.lo) as usize;
        Some(
            (0..=n)
                .map(|j| {
                    let i = self.lo + j as f64;
                    let (mut t0, mut t1) = (at(i), at(i + 1.0));
                    if self.a < 0.0 {
                        std::mem::swap(&mut t0, &mut t1);
                    }
                    let (below, above) = if self.a > 0.0 { (j == 0, j == n) } else { (j == n, j == 0) };
                    (i, if below { f64::NEG_INFINITY } else { t0 }, if above { f64::INFINITY } else { t1 })
                })
                .collect(),
        )
    }
}

impl InkEvaluator {
    /// `(warp f ...)` with coordinate `k` stepped by whole cells along its own axis (nearest-cell
    /// repetition, `(- x e (* p (clamp (floor (+ .5 (/ (- x e) p))) 0 n)))`): Ink reads f moved
    /// to each cell's own copy, only within that cell. Where every copy lies inside its cell
    /// that is exactly the union of the copies; otherwise Ink cuts copies at cell walls, which
    /// is refused.
    pub(super) fn warp_cells(&mut self, shape: Val, mut ws: [Val; 3], k: usize, cur_file: &Path) -> Result<Val, EvalError> {
        let refuse = |why: String| Ok(Val::Opaque(Refusal::new("warp", "class-2-cell-repeat", why, "Place the copies with pattern-linear, or export mesh via `ink mesh`.")));
        let Val::Stepped(st) = ws[k].clone() else { return refuse("no stepped coordinate".into()) };
        // Unclamped 1D periodic slab along x, y, or z (e.g. `sbc-fin-row` repeating `|x| - fin/2`).
        let is_unclamped_periodic = st.axis == k
            && st.lo == f64::NEG_INFINITY
            && st.hi == f64::INFINITY
            && st.lin.a[k].abs() == 1.0
            && (0..3).all(|j| j == k || st.lin.a[j] == 0.0)
            && (st.lin.a[k] / st.a + st.k).abs() < 1e-9
            && st.k.is_finite()
            && st.k != 0.0;
        if is_unclamped_periodic {
            // Repeating a prism along its extrusion folds only its Z interval.
            // Keep the unchanged XY section and let the stock bound the slabs
            // (XT connector grip cuts). A drifting step is not periodic.
            let plain_xy = matches!(&ws[0], Val::Linear(x) if x.a == [1.0, 0.0, 0.0] && x.c == 0.0) && matches!(&ws[1], Val::Linear(y) if y.a == [0.0, 1.0, 0.0] && y.c == 0.0);
            let mut section = None;
            let slab_1d = match &shape {
                Val::Solid(SolidVal { prism: Some(p), threads, provenance, .. }) if k == 2 && plain_xy && level() == 0.0 && threads.is_empty() && st.a == -st.lin.a[k] / st.k => {
                    section = Some(Profile2D { regions: p.0.clone(), provenance: provenance.clone(), ..Default::default() });
                    Some((p.1, p.2))
                }
                Val::Slab(s) if s.axis == k => Some((s.lo - level(), s.hi + level())),
                Val::Convex(cv) if cv.linear.a == [0.0; 3] && cv.abs_terms.len() == 1 => {
                    let (w, t) = &cv.abs_terms[0];
                    if *w > 0.0 && t.a[k].abs() > 1e-12 && (0..3).all(|j| j == k || t.a[j] == 0.0) {
                        let hw = (level() - cv.linear.c) / (*w * t.a[k].abs());
                        let mid = -t.c / t.a[k];
                        Some((mid - hw, mid + hw))
                    } else {
                        None
                    }
                }
                _ => None,
            };
            if let Some((s_lo, s_hi)) = slab_1d {
                if level() != 0.0 && EXACT_CTX.get() != Skip {
                    return Ok(offset_refusal("warp", "a distance offset of a periodic slab can round its clipped rims"));
                }
                let pitch = st.k.abs();
                let center = (0.5 - st.c) / st.a;
                let sgn = st.lin.a[k];
                let c0 = st.lin.c + center * sgn;
                // In cell 0 about `center`, warped coord is `u = sgn * (p[k] - center) + c0`.
                // `s_lo <= u <= s_hi` => `(s_lo - c0) / sgn .. (s_hi - c0) / sgn`.
                let (a, b) = if sgn > 0.0 { (s_lo - c0, s_hi - c0) } else { (c0 - s_hi, c0 - s_lo) };
                let lo = a.max(-0.5 * pitch);
                let hi = b.min(0.5 * pitch);
                if hi <= lo + 1e-12 {
                    return Ok(offset_refusal("warp", "periodic slab is empty"));
                }
                // The builder may skip a sliver at its padded work bounds,
                // but must never skip an entire positive cut.
                if hi - lo <= crate::region::MIN_SLAB_WIDTH {
                    return refuse("the repeated cut is too thin after clipping to its cell".into());
                }
                let slab = Region::PeriodicSlab { axis: k, lo, hi, pitch, center };
                return Ok(Val::Region(match section {
                    Some(p) => Region::Max(vec![Region::Profile(p), slab]),
                    None => slab,
                }));
            }
        }
        // An unclamped mod along x or y (std's `repeat-x` / `repeat-y`) reads one identical profile
        // per period, in either direction. Keep it unbounded until the stock fixes the range.
        let o = 1 - k.min(1);
        if k < 2
            && is_unclamped_periodic
            && let Val::Linear(other) = &ws[o]
            && other.a[k] == 0.0
            && other.a[o].abs() == 1.0
            && other.a[2] == 0.0
        {
            // A later clipping plane can round the rim even through nested
            // booleans. Keep raw tooth clearance separate from distance offsets.
            if level() != 0.0 && EXACT_CTX.get() != Skip {
                return Ok(offset_refusal("warp", "a distance offset of a periodic profile can round its clipped rims"));
            }
            let pitch = st.k.abs();
            let center = (0.5 - st.c) / st.a;
            // The step coordinate in the cell about `center`, that cell moved to the origin.
            let mut local = st.lin.clone();
            local.c += center * st.lin.a[k];
            let plain_z = matches!(&ws[2], Val::Linear(lz) if lz.a == [0.0, 0.0, 1.0] && lz.c == 0.0);
            let (cell, mut periods, z_slab) = match shape {
                Val::Profile(p) if p.threads.is_empty() => (p, [None; 2], None),
                // A Z-prism (box, box-bounds, extrude-z) repeats as its periodic 2D profile clipped to its Z slab.
                Val::Solid(s) if s.threads.is_empty() && plain_z && s.prism.is_some() => {
                    let p = s.prism.as_ref().unwrap();
                    (Profile2D { regions: p.0.clone(), provenance: s.provenance, ..Default::default() }, [None; 2], Some((p.1, p.2)))
                }
                // A row repeated again across it: a grid. The row is already in place across.
                Val::Region(Region::Periodic { cell, periods }) if periods[k].is_none() && other.a[o] == 1.0 && other.c == 0.0 => (cell, periods, None),
                _ => return refuse(format!("only a 2D profile, Z-prism, or a row of one, repeats unbounded along {}", ["x", "y"][k])),
            };
            let (lx, ly) = if k == 0 { (&local, other) } else { (other, &local) };
            let Val::Profile(mut cell) = warp_profile_2d(cell, lx, ly)? else {
                return refuse("cannot place the periodic profile".into());
            };
            cell.resolve_blend()?;
            let Some((lo, hi)) = profile_2d_bounds(&cell.regions) else {
                return refuse("cannot bound the periodic profile".into());
            };
            // Ink reads each copy only in its own cell: cut the copy at the cell's walls.
            let across = hi[o] - lo[o] + 2.0;
            let (w, h) = if k == 0 { (pitch, across) } else { (across, pitch) };
            let mid = 0.5 * (lo[o] + hi[o]);
            let strip = ops::rect_2d(w, h).map_err(EvalError::Runtime)?;
            let strip = ops::transform_regions(&strip, |p| if k == 0 { cad_values::Vec2::new(p.x, p.y + mid) } else { cad_values::Vec2::new(p.x + mid, p.y) }, 0.0, false);
            cell.regions = ops::bool_2d(&cell.regions, &strip, BooleanOp::Intersect).map_err(EvalError::Runtime)?;
            periods[k] = Some((pitch, center));
            let reg = Region::Periodic { cell, periods };
            return Ok(Val::Region(match z_slab {
                Some((zlo, zhi)) => Region::Max(vec![reg, Region::Clip(ClipItem::Slab(SlabVal { axis: 2, lo: zlo, hi: zhi }))]),
                None => reg,
            }));
        }
        let unit = (0..3).all(|j| st.lin.a[j] == if j == k { 1.0 } else { 0.0 });
        if !unit || st.axis != k {
            return refuse(format!("a cell-stepped warp coordinate must read and step along its own axis ({}); this one does not", ["x", "y", "z"][k]));
        }
        let reads_k = |w: &Val| match w {
            Val::Num(..) => false,
            Val::Linear(l) => l.a[k] != 0.0,
            Val::Convex(c) => c.linear.a[k] != 0.0 || c.abs_terms.iter().any(|(_, t)| t.a[k] != 0.0),
            _ => true,
        };
        if ws.iter().enumerate().any(|(j, w)| j != k && reads_k(w)) {
            return refuse("another warp coordinate reads the stepped axis".into());
        }
        let Some(cells) = st.cells() else {
            return refuse("a cell index must be clamped to whole-number bounds (at most 4096 cells)".into());
        };
        let mut id = LinearExpr { a: [0.0; 3], c: 0.0 };
        id.a[k] = 1.0;
        ws[k] = Val::Linear(id);
        let [wx, wy, wz] = ws;
        let base = warp_val(shape, wx, wy, wz)?;
        if matches!(base, Val::Opaque(_)) {
            return Ok(base);
        }
        let Some((b0, b1)) = axis_extent(&base, k) else {
            return refuse(format!("the repeated feature ({}) has no known extent along the step", kinds(std::slice::from_ref(&base))));
        };
        let mut copies = Vec::with_capacity(cells.len());
        for (i, lo, hi) in cells {
            // In cell i the coordinate is p[k] + lin.c + K·i: the feature moved by t.
            let t = -(st.lin.c + st.k * i);
            if b0 + t < lo - 1e-9 || b1 + t > hi + 1e-9 {
                return refuse(format!("copy {i} spans [{:.6}, {:.6}] along the step but its cell is [{lo:.6}, {hi:.6}]: Ink cuts it at the cell wall", b0 + t, b1 + t));
            }
            let mut d = [0.0; 3];
            d[k] = t;
            copies.push(transform_val(base.clone(), &ops::mat_translate(d[0], d[1], d[2]))?);
        }
        self.eval_builtin("min", copies, cur_file)
    }
}

/// The extent of a solid, or of a 2D profile across x or y, along axis `k`.
pub(super) fn axis_extent(v: &Val, k: usize) -> Option<(f64, f64)> {
    match v {
        Val::Solid(s) => s.bodies.iter().try_fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), b| {
            let (bl, bh) = b.bounds().ok()?;
            Some((lo.min(bl[k]), hi.max(bh[k])))
        }),
        Val::Profile(p) if k < 2 => profile_2d_bounds(&p.regions).map(|(lo, hi)| (lo[k], hi[k])),
        _ => None,
    }
}

/// True when `shape` has known bounds lying strictly inside `[-|d|/2, |d|/2]` along `d`, so
/// every copy `i` shifted by `i * d` lies inside its own `repeat-linear` cell without clipping.
pub(super) fn fits_in_base_cell(shape: &Val, d: [f64; 3]) -> bool {
    let len = norm3(d);
    if !(len > 0.0) {
        return true;
    }
    let u = scale3(d, 1.0 / len);
    let extent = |bmin: [f64; 3], bmax: [f64; 3]| {
        let (mut a, mut b) = (f64::INFINITY, f64::NEG_INFINITY);
        for c in 0..8 {
            let p = [if c & 1 == 0 { bmin[0] } else { bmax[0] }, if c & 2 == 0 { bmin[1] } else { bmax[1] }, if c & 4 == 0 { bmin[2] } else { bmax[2] }];
            let t = dot3(p, u);
            a = a.min(t);
            b = b.max(t);
        }
        (a, b)
    };
    let span = match shape {
        Val::Solid(s) => s.bodies.iter().try_fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), body| {
            let (bl, bh) = body.bounds().ok()?;
            let (ta, tb) = extent(bl, bh);
            Some((a.min(ta), b.max(tb)))
        }),
        Val::Profile(p) if u[2] == 0.0 => profile_2d_bounds(&p.regions).map(|(l, h)| extent([l[0], l[1], 0.0], [h[0], h[1], 0.0])),
        _ => None,
    };
    span.is_some_and(|(a, b)| a >= -0.5 * len - 1e-9 && b <= 0.5 * len + 1e-9)
}

/// Copy `i` of `n` of a `repeat-linear` along step `d` as Ink draws it: only within its cell,
/// where `p · d / |d|²` rounds to `i` (the end cells running on beyond). A copy inside its cell
/// is itself, one outside it is not drawn (`None`), one across a wall or without known finite
/// bounds is cut at the cell walls. A copy that must be cut but is read off level 0 (where Ink's
/// field jumps at the walls) refuses (`Err`).
pub(super) fn in_cell(copy: Val, d: [f64; 3], i: usize, n: usize) -> Result<Option<Val>, Val> {
    if matches!(copy, Val::Opaque(_) | Val::Num(..)) {
        return Ok(Some(copy));
    }
    let len = norm3(d);
    if !(len > 0.0) {
        return Ok(Some(copy));
    }
    let u = scale3(d, 1.0 / len);
    let lo = if i == 0 { f64::NEG_INFINITY } else { (i as f64 - 0.5) * len };
    let hi = if i + 1 == n { f64::INFINITY } else { (i as f64 + 0.5) * len };
    // The walls cut: the cell as half-spaces `n · p <= o`.
    let walls: Vec<([f64; 3], f64)> = [(lo.is_finite()).then(|| (scale3(u, -1.0), -lo)), hi.is_finite().then_some((u, hi))].into_iter().flatten().collect();
    if walls.is_empty() {
        return Ok(Some(copy));
    }
    let refuse = |why: String| {
        Val::Opaque(Refusal::new("repeat-linear", "class-2-cell-repeat", why, "Build the shape about the origin and move the row, or place the copies with pattern-linear."))
    };
    // The copy's extent along the step, from its box (holding it: conservative both ways).
    let extent = |bmin: [f64; 3], bmax: [f64; 3]| {
        let (mut a, mut b) = (f64::INFINITY, f64::NEG_INFINITY);
        for c in 0..8 {
            let p = [if c & 1 == 0 { bmin[0] } else { bmax[0] }, if c & 2 == 0 { bmin[1] } else { bmax[1] }, if c & 4 == 0 { bmin[2] } else { bmax[2] }];
            let t = dot3(p, u);
            a = a.min(t);
            b = b.max(t);
        }
        (a, b)
    };
    let span = match &copy {
        Val::Solid(s) => s.bodies.iter().try_fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), body| {
            let (bl, bh) = body.bounds().ok()?;
            let (ta, tb) = extent(bl, bh);
            Some((a.min(ta), b.max(tb)))
        }),
        Val::Profile(p) if u[2] == 0.0 => profile_2d_bounds(&p.regions).map(|(l, h)| extent([l[0], l[1], 0.0], [h[0], h[1], 0.0])),
        _ => None,
    };
    let Some((a, b)) = span else {
        if level() != 0.0 {
            return Err(refuse(format!("copy {i} has no known extent inside its cell, where Ink's field jumps; an offset of it is not replayed")));
        }
        let reg = Region::of(copy)?;
        let mut terms = vec![reg];
        for &(nrm, off) in &walls {
            terms.push(Region::Clip(ClipItem::HalfSpace(HalfSpaceVal { normal: nrm, offset: off })));
        }
        let clipped = Region::Max(terms);
        if clipped.is_empty() {
            return Ok(None);
        }
        return match clipped.into_val() {
            Ok(v) => Ok(Some(v)),
            Err(EvalError::Runtime(msg)) if msg == "the shape is empty" => Ok(None),
            Err(e) => Err(refuse(format!("cutting copy {i} at its cell: {e}"))),
        };
    };
    if a >= lo - 1e-9 && b <= hi + 1e-9 {
        return Ok(Some(copy));
    }
    if b <= lo || a >= hi {
        return Ok(None);
    }
    if level() != 0.0 {
        return Err(refuse(format!("copy {i} crosses its cell's wall, where Ink's field jumps; an offset of it is not replayed")));
    }
    match copy {
        Val::Solid(s) => {
            let mut bodies = Vec::new();
            for body in s.bodies {
                let mut acc = Some(take_body(body).map_err(|e| refuse(e.to_string()))?);
                for &(nrm, off) in &walls {
                    let Some(b) = acc.take() else { break };
                    let cut = ops::make_halfspace_box(nrm, off).map_err(refuse)?;
                    acc = boolean::boolean(b, cut, BooleanOp::Intersect).map_err(|e| refuse(format!("cutting copy {i} at its cell: {e}")))?;
                }
                bodies.extend(acc.map(Rc::new));
            }
            Ok((!bodies.is_empty()).then(|| Val::Solid(SolidVal::of(bodies, s.provenance, s.threads))))
        }
        Val::Profile(mut p) => {
            for &(nrm, off) in &walls {
                let h = ops::halfspace_2d(nrm[0], nrm[1], off).map_err(refuse)?;
                p.regions = ops::bool_2d(&p.regions, &h, BooleanOp::Intersect).map_err(refuse)?;
            }
            p.radial = None;
            p.field = None;
            p.exact = (false, false);
            p.grow_limit = 0.0;
            Ok((!p.regions.is_empty()).then_some(Val::Profile(p)))
        }
        other => Err(refuse(format!("copy {i} ({}) crosses its cell's wall", kinds(std::slice::from_ref(&other))))),
    }
}
